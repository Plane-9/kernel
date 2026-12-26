use core::time::Duration;

use abi::{
    CURRENT_OFFSET, DirEntry, MAX_FDS, NAME_MAX, NOTE_MAX, PollFd, SpawnArgs, Stat,
    StatChanges as RawChanges, clock_id,
    errno::*,
    exit_flags, fd_flags, futex_ops, kind, mmap_prot, note_actions, open_flags as of, poll_events,
    rfork_flags::{RFFD, RFMEM, RFNOTEG, RFNOWAIT, RFNS, RFPROC, RFTLS},
    seek_whence, setstat, sysnum,
};
use alloc::{
    string::{String, ToString},
    sync::Arc,
    vec::Vec,
};
use fsp::{
    AttachSpec, Credentials, FileSystemError, Metadata, NodeData, NodeKind, Permissions,
    StatChanges,
};
use galadriel::Script;
use memory::space::{USER_BASE, USER_END};
use vfs::{Node, Path};
use x86_64::{instructions::interrupts, structures::paging::PageTableFlags};

use crate::{
    arch::{fpu::FpuState, syscall::TrapFrame},
    drivers::virtio::blk,
    fs::{self, DIR_PERMS, FILE_PERMS, File, SYMLINK_PERMS, UserPath},
    task::{self, Action, End, Fd},
};

type SysResult = Result<u64, i64>;

pub extern "C" fn dispatch(regs: &mut TrapFrame) {
    interrupts::enable();
    if regs.rax == sysnum::NOTED {
        // Restores the registers saved when the handler started, rax included.
        if let Err(e) = sys_noted(regs[0], regs) {
            regs.rax = (-e) as u64;
        }
        task::note::return_to_user(regs);
        return;
    }
    let res: SysResult = match regs.rax {
        sysnum::EXIT => sys_exit(regs[0], regs[1], regs[2], regs[3], regs[4]),
        sysnum::WRITE => sys_write(regs[0], regs[1], regs[2], regs[3]),
        sysnum::READ => sys_read(regs[0], regs[1], regs[2], regs[3]),
        sysnum::OPEN => sys_open(regs[0], regs[1], regs[2], regs[3]),
        sysnum::CLOSE => sys_close(regs[0]),
        sysnum::SEEK => sys_seek(regs[0], regs[1], regs[2]),
        sysnum::BRK => sys_brk(regs[0]),
        sysnum::SPAWN => sys_spawn(regs[0]),
        sysnum::EXEC => {
            let path_ptr = regs.rdi;
            let path_len = regs.rsi;
            let args_ptr = regs.rdx;
            let args_len = regs.r10;
            let (env_ptr, env_len) = (regs.r8, regs.r9);
            sys_exec(
                path_ptr, path_len, args_ptr, args_len, env_ptr, env_len, regs,
            )
        }
        sysnum::RFORK => sys_rfork(regs.rdi, regs.rsi, regs.rdx, regs),
        sysnum::CREATE => sys_create(regs[0], regs[1], regs[2], regs[3]),
        sysnum::REMOVE => sys_remove(regs[0], regs[1]),
        sysnum::READSYM => sys_readsym(regs[0], regs[1], regs[2]),
        sysnum::PIPE => sys_pipe(regs[0], regs[1]),
        sysnum::STAT => sys_stat(regs[0], regs[1], regs[2]),
        sysnum::FSTAT => sys_fstat(regs[0], regs[1]),
        sysnum::RENAME => sys_rename(regs[0], regs[1], regs[2], regs[3]),
        sysnum::YIELD => sys_yield(),
        sysnum::SLEEP => sys_sleep(regs[0]),
        sysnum::DEFFSP => sys_deffsp(regs[0], regs[1]),
        sysnum::FSYNC => sys_fsync(regs[0]),
        sysnum::SETSTAT => sys_setstat(regs[0], regs[1], regs[2]),
        sysnum::FUTEX => sys_futex(regs[0], regs[1], regs[2], regs[3]),
        sysnum::NOTIFY => sys_notify(regs[0]),
        sysnum::MMAP => sys_mmap(regs[0], regs[1]),
        sysnum::MUNMAP => sys_munmap(regs[0], regs[1]),
        sysnum::TLS => sys_tls(regs[0]),
        sysnum::CLOCK => sys_clock(regs[0]),
        sysnum::POLL => sys_poll(regs[0], regs[1], regs[2]),
        sysnum::FDFLAGS => sys_fdflags(regs[0], regs[1]),
        sysnum::FSETSTAT => sys_fsetstat(regs[0], regs[1]),
        sysnum::NOTEACT => sys_noteact(regs[0], regs[1], regs[2]),
        _ => Err(ENOSYS),
    };
    regs.rax = match res {
        Ok(v) => v,
        Err(e) => (-e) as u64,
    };
    task::note::return_to_user(regs);
}

fn sys_exit(code: u64, flags: u64, word: u64, addr: u64, len: u64) -> SysResult {
    if flags & exit_flags::NOTE != 0 {
        task::exit_process(End::Killed(user_note(addr, len)?));
    }
    if flags & exit_flags::THREAD == 0 {
        task::exit_process(End::Exited(code as i32));
    }
    // The thread no longer runs user code, so its stack can go.
    if flags & exit_flags::UNMAP != 0 {
        sys_munmap(addr, len)?;
    }
    if flags & exit_flags::CLEAR != 0 {
        clear_and_wake(word)?;
    }
    task::exit_with(End::Exited(code as i32));
}

fn clear_and_wake(word: u64) -> Result<(), i64> {
    if word % 4 != 0 {
        return Err(EINVAL);
    }
    check(word, 4, true)?;
    write_user_bytes(word, &0u32.to_le_bytes())?;
    let space = task::space().ok_or(EINVAL)?;
    let key = (space.pml4().start_address().as_u64(), word);
    task::futex::wake(key, usize::MAX);
    Ok(())
}

const MAX_POLL_FDS: u64 = 1024;

fn sys_poll(ptr: u64, count: u64, timeout_ms: u64) -> SysResult {
    const SIZE: usize = size_of::<PollFd>();
    if count > MAX_POLL_FDS {
        return Err(EINVAL);
    }
    let len = count * SIZE as u64;
    check(ptr, len, true)?;
    let mut fds = copy_user_bytes(ptr, len)?;

    let deadline = (timeout_ms != u64::MAX).then(|| {
        let ticks = time::duration_to_ticks(Duration::from_millis(timeout_ms));
        // One extra tick, because the current one is already partly over.
        let ticks = ticks.saturating_add((timeout_ms != 0) as u64);
        time::ticks().saturating_add(ticks)
    });

    loop {
        let seen = fs::poll::changes();
        let mut ready = 0;
        let mut period: Option<u64> = None;
        for entry in fds.chunks_exact_mut(SIZE) {
            let fd = i32::from_le_bytes(entry[0..4].try_into().unwrap());
            let wanted = i16::from_le_bytes(entry[4..6].try_into().unwrap());
            let found = match fd {
                ..0 => 0,
                // Looked up each time: holding the file would keep a closed pipe open.
                _ => match task::fds().lock().get(fd as Fd) {
                    None => poll_events::NVAL,
                    Some(file) => match file.poll() {
                        Ok((events, every)) => {
                            period = [period, every].into_iter().flatten().min();
                            events
                        }
                        Err(FileSystemError::Interrupted) => return Err(EINTR),
                        Err(_) => poll_events::ERR,
                    },
                },
            };
            let always = poll_events::ERR | poll_events::HUP | poll_events::NVAL;
            let revents = found & (wanted | always);
            entry[6..8].copy_from_slice(&revents.to_le_bytes());
            ready += (revents != 0) as u64;
        }

        let now = time::ticks();
        if ready > 0 || deadline.is_some_and(|deadline| now >= deadline) {
            write_user_bytes(ptr, &fds)?;
            return Ok(ready);
        }
        let again = period.map(|ms| {
            now.saturating_add(time::duration_to_ticks(Duration::from_millis(ms)).max(1))
        });
        let until = [deadline, again].into_iter().flatten().min();
        fs::poll::wait(seen, until).map_err(|_| EINTR)?;
    }
}

fn sys_clock(id: u64) -> SysResult {
    let nanos = match id {
        clock_id::REALTIME => time::stamp().unix_nanos(),
        clock_id::MONOTONIC => time::uptime().as_nanos(),
        _ => return Err(EINVAL),
    };
    u64::try_from(nanos).map_err(|_| EINVAL)
}

fn sys_write(fd: u64, ptr: u64, len: u64, offset: u64) -> SysResult {
    // A copy: another thread may unmap the buffer while the write blocks.
    let buf = copy_user_bytes(ptr, len)?;
    let file = task::fds().lock().get(fd as _).ok_or(EBADF)?; // guard dropped here
    if !file.mode().is_write() {
        return Err(EBADF);
    }
    let written = match offset {
        CURRENT_OFFSET => file.write(&buf),
        _ => {
            file.node().ok_or(ESPIPE)?;
            file.write_at(offset, &buf)
        }
    };
    if written == Err(FileSystemError::BrokenPipe) && file.node().is_none() {
        let _ = task::note::post(task::current(), "pipe");
    }
    written.map(|n| n as u64).map_err(errno)
}

fn sys_read(fd: u64, ptr: u64, len: u64, offset: u64) -> SysResult {
    check(ptr, len, true)?;
    let file = task::fds().lock().get(fd as _).ok_or(EBADF)?;
    if !file.mode().is_read() {
        return Err(EBADF);
    }

    if file.is_dir() {
        if offset != CURRENT_OFFSET {
            file.seek(fs::SeekFrom::Start(offset)).map_err(errno)?;
        }
        let path = file.path().ok_or(EIO)?;
        return read_directory(&file, &path, ptr, len);
    }

    let len = usize::try_from(len).map_err(|_| EINVAL)?;
    if offset == CURRENT_OFFSET
        && let Some(request) = file.receive(len)
    {
        let request = request.map_err(errno)?;
        write_user_bytes(ptr, &request)?;
        return Ok(request.len() as u64);
    }
    let mut buf = Vec::new();
    buf.try_reserve_exact(len).map_err(|_| ENOMEM)?;
    buf.resize(len, 0);
    let n = match offset {
        CURRENT_OFFSET => file.read(&mut buf),
        _ => {
            file.node().ok_or(ESPIPE)?;
            file.read_at(offset, &mut buf)
        }
    }
    .map_err(errno)?;
    write_user_bytes(ptr, &buf[..n])?;
    Ok(n as u64)
}

fn errno(err: FileSystemError) -> i64 {
    use FileSystemError::*;
    match err {
        NotFound | Stale => ENOENT,
        AlreadyExists => EEXIST,
        PermissionDenied => EACCES,
        Unsupported => EOPNOTSUPP,
        NoSpace => ENOSPC,
        TooManyRedirects => ELOOP,
        NotADirectory => ENOTDIR,
        IsADirectory => EISDIR,
        NotEmpty => ENOTEMPTY,
        WouldBlock => EAGAIN,
        InvalidPath | InvalidArgument | InvalidData => EINVAL,
        BrokenPipe => EPIPE,
        CrossFsp => EXDEV,
        Interrupted => EINTR,
        _ => EIO,
    }
}

fn read_directory(file: &File, path: &Path, ptr: u64, len: u64) -> SysResult {
    const SIZE: usize = size_of::<DirEntry>(); // 280
    let len = usize::try_from(len).map_err(|_| EINVAL)?;
    if len < SIZE {
        return Err(EINVAL);
    }

    // The file offset is always a multiple of SIZE.
    let offset = file.seek(fs::SeekFrom::Current(0)).map_err(|_| EIO)?;
    let entries = fs::read_dir(path).map_err(errno)?;

    let mut out = Vec::new();
    for entry in entries.iter().skip(offset as usize / SIZE).take(len / SIZE) {
        let kind = match entry.kind {
            NodeKind::File => kind::FILE,
            NodeKind::Directory => kind::DIR,
            NodeKind::Symlink => kind::SYMLINK,
            NodeKind::Attachment => kind::ATTACHMENT,
        };
        let name = entry.name.as_bytes();
        let n = name.len().min(NAME_MAX);

        out.try_reserve(SIZE).map_err(|_| ENOMEM)?;
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&(n as u32).to_le_bytes());
        out.extend_from_slice(&0u64.to_le_bytes()); // size: use STAT
        out.extend_from_slice(&entry.node.0.to_le_bytes());
        out.extend_from_slice(&name[..n]);
        out.resize(out.len() + NAME_MAX + 1 - n, 0);
    }

    write_user_bytes(ptr, &out)?;
    file.seek(fs::SeekFrom::Start(offset + out.len() as u64))
        .map_err(|_| EIO)?;
    Ok(out.len() as u64)
}

/// Reads a path from user memory and resolves it as `fs::user_path` does.
fn user_path(ptr: u64, len: u64) -> Result<UserPath, i64> {
    fs::user_path(&copy_path(ptr, len)?).map_err(errno)
}

fn copy_path(ptr: u64, len: u64) -> Result<String, i64> {
    if len > MAX_PATH {
        return Err(ENAMETOOLONG);
    }
    String::from_utf8(copy_user_bytes(ptr, len)?).map_err(|_| EINVAL)
}

/// Fails unless what `path` leads to is a directory, when its text requires one.
fn check_dir_only(path: &UserPath) -> Result<(), i64> {
    if path.dir_only && !fs::stat(&path.path).map_err(errno)?.is_dir() {
        return Err(ENOTDIR);
    }
    Ok(())
}

/// The permissions in `mode`, if it has nothing else.
fn to_perms(mode: u64) -> Result<u16, i64> {
    match mode {
        0..=0o777 => Ok(mode as u16),
        _ => Err(EINVAL),
    }
}

fn sys_open(path_ptr: u64, path_len: u64, flags: u64, mode: u64) -> SysResult {
    let user = user_path(path_ptr, path_len)?;
    match check_dir_only(&user) {
        // As on Linux, `open` cannot create a directory.
        Err(ENOENT) if flags & of::CREATE != 0 => return Err(EISDIR),
        other => other?,
    }

    let perms = match flags & of::MODE {
        0 => FILE_PERMS,
        _ => to_perms(mode)?,
    };
    let opts = fs::OpenOptions::new()
        .perms(perms)
        .read(flags & of::READ != 0)
        .write(flags & of::WRITE != 0)
        .append(flags & of::APPEND != 0)
        .create(flags & of::CREATE != 0)
        .truncate(flags & of::TRUNC != 0)
        .create_new(flags & of::CREATE != 0 && flags & of::EXCL != 0);

    let file = fs::open(&user.path, opts).map_err(errno)?;
    let fds = task::fds();
    let mut fds = fds.lock();
    let fd = fds.insert(file).ok_or(EMFILE)?;
    if flags & of::CLOEXEC != 0 {
        fds.set_cloexec(fd, true);
    }
    Ok(fd as u64)
}

fn sys_close(fd: u64) -> SysResult {
    task::fds().lock().remove(fd as _).ok_or(EBADF)?;
    Ok(0)
}

fn sys_seek(fd: u64, offset: u64, whence: u64) -> SysResult {
    let file = task::fds().lock().get(fd as _).ok_or(EBADF)?;
    file.node().ok_or(ESPIPE)?;
    let delta = offset as i64;
    let pos = match whence {
        seek_whence::SET => fs::SeekFrom::Start(u64::try_from(delta).map_err(|_| EINVAL)?),
        seek_whence::CUR => fs::SeekFrom::Current(delta),
        seek_whence::END => fs::SeekFrom::End(delta),
        _ => return Err(EINVAL),
    };
    file.seek(pos).map_err(errno)
}

fn sys_brk(new: u64) -> SysResult {
    let space = task::space().ok_or(EINVAL)?;
    let r = space.brk(new);
    r.ok_or(ENOMEM)
}

const MAX_PATH: u64 = 4096;
const MAX_ARGS: u64 = 64 * 1024;
const MAX_ELF: usize = 16 * 1024 * 1024;
/// How many interpreters may follow each other, since one can be a script too.
const MAX_INTERPRETERS: usize = 4;

/// The NUL-terminated strings of an argument or environment block.
fn copy_strings(ptr: u64, len: u64) -> Result<Vec<u8>, i64> {
    if len > MAX_ARGS {
        return Err(E2BIG);
    }
    let strings = copy_user_bytes(ptr, len)?;
    if strings.last().is_some_and(|&b| b != 0) {
        return Err(EINVAL);
    }
    Ok(strings)
}

fn sys_spawn(args_ptr: u64) -> SysResult {
    const SIZE: u64 = size_of::<SpawnArgs>() as u64;
    let raw = copy_user_bytes(args_ptr, SIZE)?;
    let mut words = raw
        .chunks_exact(8)
        .map(|w| u64::from_le_bytes(w.try_into().unwrap()));
    let mut next = || words.next().unwrap();
    let request = SpawnArgs {
        size: next(),
        path: next(),
        path_len: next(),
        args: next(),
        args_len: next(),
        env: next(),
        env_len: next(),
        fdmap: next(),
        fdmap_len: next(),
    };
    if request.size != SIZE || request.fdmap_len % 16 != 0 {
        return Err(EINVAL);
    }

    let path = copy_path(request.path, request.path_len)?;
    let args = copy_strings(request.args, request.args_len)?;
    let env = copy_strings(request.env, request.env_len)?;

    if request.fdmap_len > 16 * MAX_FDS as u64 {
        return Err(EINVAL);
    }
    let fdmap_bytes = copy_user_bytes(request.fdmap, request.fdmap_len)?;
    let mut fdmap = Vec::new();
    fdmap
        .try_reserve_exact(fdmap_bytes.len() / 16)
        .map_err(|_| ENOMEM)?;
    for chunk in fdmap_bytes.chunks_exact(16) {
        let from = u64::from_le_bytes(chunk[0..8].try_into().unwrap());
        let to = u64::from_le_bytes(chunk[8..16].try_into().unwrap());
        if to >= MAX_FDS as u64 {
            return Err(EBADF);
        }
        fdmap.push((from, to));
    }

    let mut closed = Vec::new();
    let fds = {
        let table = task::fds();
        let table = table.lock();
        if fdmap.is_empty() {
            let mut child = table.clone();
            closed = child.close_on_exec();
            child
        } else {
            table.clone_with_fdmap(&fdmap)
        }
    };
    drop(closed);

    let Program { name, image, args } = load_program(path, args)?;

    crate::exec::spawn_elf_with_fds(name.as_str(), fds, Arc::from(image), args, env)
        .map(|id| id as u64)
        .map_err(exec_errno)
}

fn sys_exec(
    path_ptr: u64,
    path_len: u64,
    args_ptr: u64,
    args_len: u64,
    env_ptr: u64,
    env_len: u64,
    frame: &mut TrapFrame,
) -> SysResult {
    let path = copy_path(path_ptr, path_len)?;
    let args = copy_strings(args_ptr, args_len)?;
    let env = copy_strings(env_ptr, env_len)?;

    let Program { image, args, .. } = load_program(path, args)?;
    let prepared = crate::exec::prepare_elf(&image, &args, &env).map_err(exec_errno)?;
    drop(image);
    drop(args);
    drop(env);

    let crate::exec::PreparedImage {
        space,
        entry_point,
        stack_pointer,
    } = prepared;
    let new_space = Arc::try_new(space).map_err(|_| ENOMEM)?;
    // As on Linux, the new program starts alone in its process.
    task::kill_others(End::Exited(0));
    let old_space = task::replace_current_space(new_space).map_err(|new_space| {
        drop(new_space);
        EINVAL
    })?;
    drop(old_space);

    task::unshare_fds();
    let closed = task::fds().lock().close_on_exec();
    drop(closed);

    frame.replace_user_context(entry_point, stack_pointer);
    // The old program's handler is gone with its memory.
    task::note::reset();
    Ok(0)
}

struct Program {
    /// The file that was asked for, even if an interpreter runs it.
    name: Path,
    image: Vec<u8>,
    args: Vec<u8>,
}

/// Reads the program at `path`, or the interpreter that runs it if it is a script.
fn load_program(mut path: String, mut args: Vec<u8>) -> Result<Program, i64> {
    let user = fs::user_path(&path).map_err(errno)?;
    let mut image = read_executable(&user)?;
    let mut interpreters = 0;
    while let Some(script) = Script::parse(&image) {
        interpreters += 1;
        if interpreters > MAX_INTERPRETERS {
            return Err(ELOOP);
        }
        args = script.args(&path, &args);
        path = String::from(script.interpreter);
        image = read_executable(&fs::user_path(&path).map_err(errno)?)?;
    }
    Ok(Program {
        name: user.path,
        image,
        args,
    })
}

fn read_executable(user: &UserPath) -> Result<Vec<u8>, i64> {
    check_dir_only(user)?;
    let path = fs::canonicalize(&user.path).map_err(errno)?;
    fs::check_executable(&path).map_err(errno)?;
    let file = fs::open(&path, fs::OpenOptions::new().read(true)).map_err(errno)?;
    file.read_up_to(MAX_ELF).map_err(|e| match e {
        FileSystemError::OutOfBounds => EFBIG,
        FileSystemError::NoSpace => ENOMEM,
        _ => EIO,
    })
}

fn exec_errno(e: crate::exec::ExecError) -> i64 {
    use crate::exec::ExecError::*;
    match e {
        Elf(galadriel::ElfError::OutOfMemory) => ENOMEM,
        Elf(_) | OutsideUserWindow | WritableExecutable => ENOEXEC,
        LoadFailed => EFAULT,
        Map(_) | NoMemory => ENOMEM,
        Io(_) => EIO,
        ArgsTooBig => E2BIG,
        ArgsNotTerminated => EINVAL,
    }
}

fn sys_create(path_ptr: u64, path_len: u64, args_ptr: u64, args_len: u64) -> SysResult {
    let user = user_path(path_ptr, path_len)?;
    let path = &user.path;

    let args_bytes = copy_user_bytes(args_ptr, args_len)?;
    let args_str = core::str::from_utf8(&args_bytes).map_err(|_| EINVAL)?;
    let args: Vec<&str> = args_str.split('\0').filter(|s| !s.is_empty()).collect();

    let perms_at = |i: usize, default: u16| match args.get(i) {
        Some(mode) => to_perms(u64::from_str_radix(mode, 8).map_err(|_| EINVAL)?),
        None => Ok(default),
    };
    let kind = args.first().ok_or(EINVAL)?;
    // Only a directory may be named with a trailing slash.
    if user.dir_only && *kind != "dir" {
        return Err(if user.dot { EEXIST } else { ENOENT });
    }
    match kind {
        &"file" => {
            let size = args
                .get(1)
                .map(|num_str| num_str.parse::<u64>().map_err(|_| EINVAL))
                .transpose()?;

            fs::create(path, NodeData::File { size }, perms_at(2, FILE_PERMS)?).map_err(errno)?;
            Ok(0)
        }
        &"dir" => {
            fs::create(path, NodeData::Directory, perms_at(1, DIR_PERMS)?).map_err(errno)?;
            Ok(0)
        }
        &"sym" => {
            let target_str = args.get(1).ok_or(EINVAL)?;
            let target = target_str.to_string();

            fs::create(path, NodeData::Symlink { target }, SYMLINK_PERMS).map_err(errno)?;
            Ok(0)
        }
        // &"hard" => {}
        &"att" => {
            let provider = args.get(1).ok_or(EINVAL)?.to_string();
            let args = args.get(2).unwrap_or(&"").to_string();

            fs::create(
                path,
                NodeData::Attachment(AttachSpec { provider, args }),
                DIR_PERMS,
            )
            .map_err(errno)?;
            Ok(0)
        }
        _ => Err(EINVAL),
    }
}

fn sys_remove(path_ptr: u64, path_len: u64) -> SysResult {
    let user = user_path(path_ptr, path_len)?;
    if user.dot {
        return Err(EINVAL);
    }
    // A trailing slash does not follow a symlink here: `rm link/` is an error.
    if user.dir_only && !fs::stat_no_follow(&user.path).map_err(errno)?.is_dir() {
        return Err(ENOTDIR);
    }

    fs::remove(&user.path).map_err(errno)?;
    Ok(0)
}

fn sys_readsym(path_ptr: u64, path_len: u64, buf_ptr: u64) -> SysResult {
    check(buf_ptr, MAX_PATH, true)?;

    let user = user_path(path_ptr, path_len)?;
    // With a trailing slash the link is followed, to a directory.
    check_dir_only(&user)?;
    if user.dir_only {
        return Err(EINVAL);
    }

    let meta = fs::stat_no_follow(&user.path).map_err(errno)?;
    if let NodeData::Symlink { target } = meta.kind {
        let bytes = target.as_bytes();
        write_user_bytes(buf_ptr, &bytes[..bytes.len().min(MAX_PATH as usize)])?;
        Ok(bytes.len() as u64)
    } else {
        Err(EINVAL)
    }
}

fn sys_setstat(path_ptr: u64, path_len: u64, changes_ptr: u64) -> SysResult {
    let user = user_path(path_ptr, path_len)?;
    check_dir_only(&user)?;
    let changes = user_changes(changes_ptr)?;
    fs::set_stat(&user.path, &changes).map_err(change_errno)?;
    Ok(0)
}

fn sys_fsetstat(fd: u64, changes_ptr: u64) -> SysResult {
    let changes = user_changes(changes_ptr)?;
    let file = task::fds().lock().get(fd as Fd).ok_or(EBADF)?;
    file.node().ok_or(EINVAL)?;
    file.set_stat(&changes).map_err(change_errno)?;
    Ok(0)
}

fn change_errno(err: FileSystemError) -> i64 {
    match err {
        // As on Linux, changing what is not yours is EPERM.
        FileSystemError::PermissionDenied => EPERM,
        err => errno(err),
    }
}

fn user_changes(changes_ptr: u64) -> Result<StatChanges, i64> {
    let raw = copy_user_bytes(changes_ptr, size_of::<RawChanges>() as u64)?;
    let u32_at = |at: usize| u32::from_le_bytes(raw[at..at + 4].try_into().unwrap());
    let u64_at = |at: usize| u64::from_le_bytes(raw[at..at + 8].try_into().unwrap());
    let mask = u32_at(0);
    if mask & !setstat::ALL != 0 || (mask & setstat::MODE != 0 && u32_at(4) > 0o777) {
        return Err(EINVAL);
    }
    let field = |bit: u32| mask & bit != 0;
    Ok(StatChanges {
        perms: field(setstat::MODE).then(|| Permissions::from_octal(u32_at(4) as u16)),
        uid: field(setstat::UID).then(|| u32_at(8)),
        gid: field(setstat::GID).then(|| u32_at(12)),
        size: field(setstat::SIZE).then(|| u64_at(16)),
        modified: field(setstat::MTIME).then(|| u64_at(24)),
        name: None,
    })
}

fn sys_fdflags(fd: u64, flags: u64) -> SysResult {
    let fds = task::fds();
    let mut fds = fds.lock();
    let old = fds.cloexec(fd as _).ok_or(EBADF)?;
    if flags != u64::MAX {
        fds.set_cloexec(fd as _, flags & fd_flags::CLOEXEC != 0);
    }
    Ok(if old { fd_flags::CLOEXEC } else { 0 })
}

fn sys_pipe(fds_ptr: u64, flags: u64) -> SysResult {
    check(fds_ptr, 8, true)?;

    let (read, write) = File::pipe();

    let (r, w) = {
        let fds = task::fds();
        let mut fds = fds.lock();

        let r = fds.insert(read).ok_or(EMFILE)?;
        let Some(w) = fds.insert(write) else {
            fds.remove(r);
            return Err(EMFILE);
        };
        if flags & of::CLOEXEC != 0 {
            fds.set_cloexec(r, true);
            fds.set_cloexec(w, true);
        }
        (r, w)
    };

    let mut out = [0; 8];
    out[0..4].copy_from_slice(&(r as u32).to_le_bytes());
    out[4..8].copy_from_slice(&(w as u32).to_le_bytes());
    write_user_bytes(fds_ptr, &out)?;
    Ok(0)
}

fn sys_stat(path_ptr: u64, path_len: u64, stat_ptr: u64) -> SysResult {
    let user = user_path(path_ptr, path_len)?;
    check_dir_only(&user)?;

    let node = fs::resolve(&user.path).map_err(errno)?;
    let meta = fs::stat_for(node).map_err(|_| EIO)?;
    write_stat(stat_ptr, &to_stat(node, &meta))
}

fn sys_fstat(fd: u64, stat_ptr: u64) -> SysResult {
    let file = task::fds().lock().get(fd as Fd).ok_or(EBADF)?;
    let Some(node) = file.node() else {
        let owner = fs::owner();
        let pipe = Stat {
            struct_size: size_of::<Stat>() as u32,
            kind: kind::PIPE,
            mode: 0o600,
            nlink: 1,
            uid: owner.uid,
            gid: owner.gid,
            ..Default::default()
        };
        return write_stat(stat_ptr, &pipe);
    };
    let meta = fs::stat_for(node).map_err(|_| EIO)?;
    write_stat(stat_ptr, &to_stat(node, &meta))
}

fn write_stat(out_ptr: u64, st: &Stat) -> SysResult {
    // The first 4 bytes of the user's struct are its size.
    let hdr = copy_user_bytes(out_ptr, 4)?;
    let caller = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as usize;
    if caller < 8 {
        return Err(EINVAL); // too small to hold even kind
    }
    let n = caller.min(size_of::<Stat>());
    check(out_ptr, n as u64, true)?;

    let bytes =
        unsafe { core::slice::from_raw_parts(st as *const Stat as *const u8, size_of::<Stat>()) };
    write_user_bytes(out_ptr, &bytes[..n])?;
    Ok(0)
}

fn to_stat(node: Node, meta: &Metadata) -> Stat {
    let kind = match meta.kind {
        NodeData::Directory => kind::DIR,
        NodeData::File { .. } if fs::with_vfs(|vfs| vfs.is_provided_by(node.instance, "dev")) => {
            kind::DEVICE
        }
        NodeData::File { .. } => kind::FILE,
        NodeData::Symlink { .. } => kind::SYMLINK,
        NodeData::Attachment(_) => kind::ATTACHMENT,
    };

    Stat {
        struct_size: size_of::<Stat>() as u32,
        kind,
        size: meta.size().unwrap_or(0),
        mode: meta.perms.to_bits() as u32,
        nlink: 1,
        mtime: meta.modified.unwrap_or(0),
        ino: node.id.0,
        dev: node.instance.0,
        uid: meta.owner.uid,
        gid: meta.owner.gid,
        ..Default::default() // ctime = 0
    }
}

fn sys_rename(
    old_path_ptr: u64,
    old_path_len: u64,
    new_path_ptr: u64,
    new_path_len: u64,
) -> SysResult {
    let old = user_path(old_path_ptr, old_path_len)?;
    let new = user_path(new_path_ptr, new_path_len)?;
    if old.dot || new.dot {
        return Err(EBUSY);
    }
    // A trailing slash on either name requires the source to be a directory.
    if (old.dir_only || new.dir_only) && !fs::stat_no_follow(&old.path).map_err(errno)?.is_dir() {
        return Err(ENOTDIR);
    }

    fs::rename(&old.path, &new.path).map_err(errno)?;
    Ok(0)
}

fn sys_yield() -> SysResult {
    task::yield_now();
    Ok(0)
}

fn sys_sleep(ms: u64) -> SysResult {
    task::sleep(Duration::from_millis(ms));
    if task::interrupted() {
        return Err(EINTR);
    }
    Ok(0)
}

fn sys_notify(handler: u64) -> SysResult {
    if handler >= USER_END || (handler != 0 && handler < USER_BASE) {
        return Err(EINVAL);
    }
    task::note::set_handler(handler);
    Ok(0)
}

fn user_note(ptr: u64, len: u64) -> Result<String, i64> {
    if len == 0 || len > NOTE_MAX as u64 {
        return Err(EINVAL);
    }
    String::from_utf8(copy_user_bytes(ptr, len)?).map_err(|_| EINVAL)
}

fn sys_noteact(note_ptr: u64, note_len: u64, action: u64) -> SysResult {
    let note = user_note(note_ptr, note_len)?;
    let old = match task::note::action(&note) {
        Action::Default => note_actions::DEFAULT,
        Action::Ignore => note_actions::IGNORE,
        Action::Catch => note_actions::CATCH,
    };
    let action = match action {
        u64::MAX => return Ok(old),
        note_actions::DEFAULT => Action::Default,
        note_actions::IGNORE => Action::Ignore,
        note_actions::CATCH => Action::Catch,
        _ => return Err(EINVAL),
    };
    if !task::note::set_action(&note, action) {
        return Err(EINVAL);
    }
    Ok(old)
}

/// Flags user code may set: carry, parity, adjust, zero, sign, direction and overflow.
const USER_FLAGS: u64 = 0xcd5;
/// Interrupts on, and the bit that is always set.
const REQUIRED_FLAGS: u64 = 0x202;

fn sys_noted(saved_at: u64, frame: &mut TrapFrame) -> Result<(), i64> {
    let regs = size_of::<TrapFrame>();
    let bytes = copy_user_bytes(saved_at, (regs + FpuState::SIZE) as u64)?;
    let mut saved = TrapFrame::default();
    unsafe {
        core::ptr::copy_nonoverlapping(
            bytes.as_ptr(),
            &mut saved as *mut TrapFrame as *mut u8,
            regs,
        );
    }
    let mut fpu = FpuState([0; FpuState::SIZE]);
    fpu.0.copy_from_slice(&bytes[regs..]);
    fpu.sanitize();
    // Returning to these must not leave user mode or fault in the kernel.
    if saved.rip >= USER_END || saved.rsp > USER_END {
        return Err(EINVAL);
    }
    saved.cs = frame.cs;
    saved.ss = frame.ss;
    saved.rflags = saved.rflags & USER_FLAGS | REQUIRED_FLAGS;
    *frame = saved;
    fpu.restore();
    task::note::noted();
    Ok(())
}

fn sys_deffsp(name_ptr: u64, name_len: u64) -> SysResult {
    // Clients trust a provider by its name, which is free while its server is not running.
    if task::try_credentials().is_none_or(|cred| cred.uid != Credentials::SYS) {
        return Err(EPERM);
    }
    if name_len > NAME_MAX as u64 {
        return Err(ENAMETOOLONG);
    }
    let bytes = copy_user_bytes(name_ptr, name_len)?;
    let name = core::str::from_utf8(&bytes).map_err(|_| EINVAL)?;
    let file = File::serve(name).map_err(errno)?;
    let fd = task::fds().lock().insert(file).ok_or(EMFILE)?;
    Ok(fd as u64)
}

fn sys_mmap(len: u64, prot: u64) -> SysResult {
    if prot & !(mmap_prot::READ | mmap_prot::WRITE | mmap_prot::EXEC) != 0 {
        return Err(EINVAL);
    }
    let mut flags = PageTableFlags::empty();
    match (prot & mmap_prot::WRITE != 0, prot & mmap_prot::EXEC != 0) {
        (true, true) => return Err(EINVAL),
        (true, false) => flags |= PageTableFlags::WRITABLE | PageTableFlags::NO_EXECUTE,
        (false, false) => flags |= PageTableFlags::NO_EXECUTE,
        (false, true) => {}
    }
    let space = task::space().ok_or(EINVAL)?;
    space.mmap(len, flags).ok_or(ENOMEM)
}

fn sys_munmap(addr: u64, len: u64) -> SysResult {
    let space = task::space().ok_or(EINVAL)?;
    if !space.munmap(addr, len) {
        return Err(EINVAL);
    }
    Ok(0)
}

fn sys_tls(addr: u64) -> SysResult {
    // Past the user half the address would not be canonical, and writing it would fault.
    if addr > USER_END {
        return Err(EINVAL);
    }
    task::set_fs_base(addr);
    Ok(0)
}

fn sys_futex(addr: u64, op: u64, value: u64, timeout_ns: u64) -> SysResult {
    if addr % 4 != 0 {
        return Err(EINVAL);
    }
    check(addr, 4, false)?;
    let space = task::space().ok_or(EINVAL)?;
    let key = (space.pml4().start_address().as_u64(), addr);
    match op {
        futex_ops::WAIT => {
            let deadline = (timeout_ns != u64::MAX).then(|| {
                let ticks = time::duration_to_ticks(Duration::from_nanos(timeout_ns));
                time::ticks().saturating_add(ticks).saturating_add(1)
            });
            // Unmapped meanwhile, the word no longer holds `value`.
            let holds = || {
                let mut word = [0; 4];
                space.read_from_user(addr, &mut word) && u32::from_le_bytes(word) == value as u32
            };
            match task::futex::wait(key, holds, deadline) {
                Ok(()) => Ok(0),
                Err(task::futex::WaitError::Changed) => Err(EAGAIN),
                Err(task::futex::WaitError::TimedOut) => Err(ETIMEDOUT),
                Err(task::futex::WaitError::Interrupted) => Err(EINTR),
            }
        }
        futex_ops::WAKE => Ok(task::futex::wake(key, value as usize) as u64),
        _ => Err(EINVAL),
    }
}

/// The filesystems write through to the disks, so only what those still hold is left.
fn sys_fsync(fd: u64) -> SysResult {
    let file = task::fds().lock().get(fd as Fd).ok_or(EBADF)?;
    file.node().ok_or(EINVAL)?;
    blk::flush_all().map_err(errno)?;
    Ok(0)
}

fn sys_rfork(flags: u64, stack: u64, tls: u64, frame: &TrapFrame) -> SysResult {
    const ALL: u64 = RFPROC | RFFD | RFNS | RFNOWAIT | RFMEM | RFNOTEG | RFTLS;
    if flags & RFPROC == 0 || flags & !ALL != 0 || (flags & RFTLS != 0 && flags & RFMEM == 0) {
        return Err(EINVAL);
    }
    let waitable = if flags & RFNOWAIT != 0 {
        task::Waitable::No
    } else {
        task::Waitable::Yes
    };
    let space = task::space().ok_or(EINVAL)?;
    let mut child = *frame;
    child.rax = 0;
    if flags & RFMEM != 0 {
        // A thread shares everything, but cannot share the parent's stack.
        if flags & (RFFD | RFNS | RFNOTEG) != 0
            || stack % 16 != 0
            || stack < USER_BASE
            || stack > USER_END
        {
            return Err(EINVAL);
        }
        child.rsp = stack;
        let tls = if flags & RFTLS != 0 { tls } else { 0 };
        // As in `sys_tls`: a non-canonical address would fault in the kernel.
        if tls > USER_END {
            return Err(EINVAL);
        }
        return task::spawn_thread(tls, waitable, &child).ok_or(ENOMEM);
    }
    let child_space = Arc::try_new(space.try_clone().ok_or(ENOMEM)?).map_err(|_| ENOMEM)?;
    let share = task::Share {
        fds: flags & RFFD == 0,
        ns: flags & RFNS == 0,
        cwd: false,
    };
    let new_group = flags & RFNOTEG != 0;
    task::fork_current(child_space, share, new_group, waitable, &child).ok_or(ENOMEM)
}

fn check(ptr: u64, len: u64, write: bool) -> Result<(), i64> {
    if len == 0 {
        return Ok(());
    }
    let Some(end) = ptr.checked_add(len) else {
        return Err(EFAULT);
    };
    if ptr < USER_BASE || end > USER_END {
        return Err(EFAULT);
    }
    let ok = task::space().is_some_and(|s| s.is_user_range_ok(ptr, len, write));
    if !ok {
        return Err(EFAULT);
    }
    Ok(())
}

fn write_user_bytes(ptr: u64, bytes: &[u8]) -> Result<(), i64> {
    if bytes.is_empty() {
        return Ok(());
    }
    let space = task::space().ok_or(EFAULT)?;
    if space.write_to_user(ptr, bytes) {
        Ok(())
    } else {
        Err(EFAULT)
    }
}

fn copy_user_bytes(ptr: u64, len: u64) -> Result<Vec<u8>, i64> {
    check(ptr, len, false)?;
    let mut copy = Vec::new();
    if len == 0 {
        return Ok(copy);
    }
    copy.try_reserve_exact(len as usize).map_err(|_| ENOMEM)?;
    copy.resize(len as usize, 0);
    let space = task::space().ok_or(EFAULT)?;
    if !space.read_from_user(ptr, &mut copy) {
        return Err(EFAULT);
    }
    Ok(copy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_user_ranges_return_efault() {
        for (ptr, len) in [
            (0, 1),
            (USER_END, 1),
            (0x0000_8000_0000_0000, 1),
            (0xffff_8000_0000_0000, 1),
            (u64::MAX, 1),
            (USER_BASE, u64::MAX),
        ] {
            assert_eq!(check(ptr, len, false), Err(EFAULT));
            assert_eq!(copy_user_bytes(ptr, len).err(), Some(EFAULT));
            assert_eq!(check(ptr, len, true), Err(EFAULT));
        }
    }

    #[test]
    fn zero_length_slices_do_not_validate_or_dereference_the_pointer() {
        assert!(copy_user_bytes(u64::MAX, 0).unwrap().is_empty());
        assert!(write_user_bytes(0x0000_8000_0000_0000, &[]).is_ok());
    }
}
