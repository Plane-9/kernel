// SPDX-License-Identifier: MPL-2.0

//! Notes: short messages posted to a process, run by its handler or ending it, as in Plan 9.

use x86_64::instructions::interrupts;

use super::{KillError, with};
use crate::arch::{fpu::FpuState, syscall::TrapFrame};

pub const MAX_NOTE: usize = 128;

/// Below the stack pointer, x86-64 code may keep data the handler must not overwrite.
const RED_ZONE: u64 = 128;

pub fn post(id: u64, note: &str) -> Result<(), KillError> {
    with(|s| {
        let process = s.get(id).ok_or(KillError::NotFound)?.process();
        s.post(process, note)
    })
}

pub fn post_group(group: u64, note: &str) -> usize {
    with(|s| s.post_group(group, note))
}

pub fn group_of(id: u64) -> Option<u64> {
    with(|s| s.group_of(s.get(id)?.process()))
}

pub fn set_group(id: u64, group: u64) -> Result<(), KillError> {
    with(|s| {
        let process = s.get(id).ok_or(KillError::NotFound)?.process();
        s.set_group(process, group)
    })
}

/// 0 makes notes end the process again.
pub fn set_handler(handler: u64) {
    with(|s| s.set_handler(s.current_task().process(), handler));
}

pub fn noted() {
    with(|s| s.noted(s.current()));
}

/// On the way back to user code: exits a killed task, or starts the handler on a note.
/// User code holds no kernel locks, so this is safe even from an interrupt.
pub fn return_to_user(frame: &mut TrapFrame) {
    if super::killed() {
        interrupts::enable();
        super::exit_killed();
    }
    let Some((handler, note)) = with(|s| s.take_note(s.current())) else {
        return;
    };
    if enter_handler(frame, handler, &note).is_none() {
        // Without room on its stack for the note, the process cannot handle it.
        let _ = with(|s| s.kill(s.current()));
        interrupts::enable();
        super::exit_killed();
    }
}

/// The handler gets the saved registers, to pass back to NOTED, and the note. The saved
/// floating-point state follows the registers, and the handler starts with a clean one.
fn enter_handler(frame: &mut TrapFrame, handler: u64, note: &str) -> Option<()> {
    let space = super::space()?;
    let note_at = frame.rsp.checked_sub(RED_ZONE + note.len() as u64)?;
    let fpu_at = (note_at & !15).checked_sub(FpuState::SIZE as u64)?;
    let saved_at = fpu_at.checked_sub(size_of::<TrapFrame>() as u64)?;
    // Where a return address would be, so the handler starts aligned as after a call.
    let sp = saved_at.checked_sub(8)?;
    let saved = unsafe {
        core::slice::from_raw_parts(
            frame as *const TrapFrame as *const u8,
            size_of::<TrapFrame>(),
        )
    };
    let written = space.write_to_user(note_at, note.as_bytes())
        && space.write_to_user(fpu_at, &FpuState::current().0)
        && space.write_to_user(saved_at, saved)
        && space.write_to_user(sp, &0u64.to_le_bytes());
    if !written {
        return None;
    }
    FpuState::default().restore();
    frame.rip = handler;
    frame.rsp = sp;
    frame.rdi = saved_at;
    frame.rsi = note_at;
    frame.rdx = note.len() as u64;
    Some(())
}
