use crate::arch::gdt;
use core::ops::Index;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct TrapFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub rbp: u64,
    pub rbx: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rax: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

impl TrapFrame {
    pub fn arg(&self, n: usize) -> &u64 {
        match n {
            0 => &self.rdi,
            1 => &self.rsi,
            2 => &self.rdx,
            3 => &self.r10,
            4 => &self.r8,
            5 => &self.r9,
            _ => panic!("invalid syscall argument index"),
        }
    }

    pub fn replace_user_context(&mut self, rip: u64, rsp: u64) {
        self.r15 = 0;
        self.r14 = 0;
        self.r13 = 0;
        self.r12 = 0;
        self.rbp = 0;
        self.rbx = 0;
        self.r11 = 0;
        self.r10 = 0;
        self.r9 = 0;
        self.r8 = 0;
        self.rdi = 0;
        self.rsi = 0;
        self.rdx = 0;
        self.rcx = 0;
        self.rax = 0;
        self.rip = rip;
        self.rflags = 0x202;
        self.rsp = rsp;
    }

    pub fn user(rip: u64, rsp: u64) -> Self {
        let (cs, ss) = gdt::user_selectors();
        let mut frame = Self {
            cs: cs.0 as u64,
            ss: ss.0 as u64,
            ..Default::default()
        };
        frame.replace_user_context(rip, rsp);
        frame
    }
}

impl Index<usize> for TrapFrame {
    type Output = u64;

    fn index(&self, index: usize) -> &Self::Output {
        self.arg(index)
    }
}

#[unsafe(naked)]
pub extern "C" fn entry() {
    core::arch::naked_asm!(
        "push rax", "push rcx", "push rdx", "push rsi", "push rdi",
        "push r8", "push r9", "push r10", "push r11",
        "push rbx", "push rbp", "push r12", "push r13", "push r14", "push r15",
        "cli",
        "cld",
        "pushfq",
        "pop rax",
        "btr rax, 8",
        "btr rax, 9",
        "btr rax, 10",
        "btr rax, 18",
        "push rax",
        "popfq",
        "mov rdi, rsp",
        "call {dispatch}",
        "pop r15", "pop r14", "pop r13", "pop r12", "pop rbp", "pop rbx",
        "pop r11", "pop r10", "pop r9", "pop r8",
        "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rax",
        "iretq",
        dispatch = sym crate::syscall::dispatch,
    )
}

/// The timer IRQ, with the same frame as a syscall so it can send user code to a note handler.
#[unsafe(naked)]
pub extern "C" fn timer_entry() {
    core::arch::naked_asm!(
        "push rax", "push rcx", "push rdx", "push rsi", "push rdi",
        "push r8", "push r9", "push r10", "push r11",
        "push rbx", "push rbp", "push r12", "push r13", "push r14", "push r15",
        "cld",
        "mov rdi, rsp",
        "call {timer}",
        "pop r15", "pop r14", "pop r13", "pop r12", "pop rbp", "pop rbx",
        "pop r11", "pop r10", "pop r9", "pop r8",
        "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rax",
        "iretq",
        timer = sym crate::drivers::pit::handler,
    )
}

/// Defines the entry of a CPU exception, which calls `handler(frame, error, vector)` with the
/// same frame as a syscall. The error code, if the CPU pushes one, is where `rax` belongs.
macro_rules! exception_entry {
    ($name:ident, $vector:literal, $first:literal, $handler:path) => {
        #[unsafe(naked)]
        pub extern "C" fn $name() {
            core::arch::naked_asm!(
                $first,
                "push rcx", "push rdx", "push rsi", "push rdi",
                "push r8", "push r9", "push r10", "push r11",
                "push rbx", "push rbp", "push r12", "push r13", "push r14", "push r15",
                "cld",
                "pushfq",
                "btr qword ptr [rsp], 18",
                "popfq",
                "mov rdi, rsp",
                "mov rsi, rax",
                "mov edx, {vector}",
                "call {handler}",
                "pop r15", "pop r14", "pop r13", "pop r12", "pop rbp", "pop rbx",
                "pop r11", "pop r10", "pop r9", "pop r8",
                "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rax",
                "iretq",
                vector = const $vector,
                handler = sym $handler,
            )
        }
    };
    ($name:ident, $vector:literal, $handler:path) => {
        exception_entry!($name, $vector, "push rax\nxor eax, eax", $handler);
    };
    ($name:ident, $vector:literal, with_error, $handler:path) => {
        exception_entry!($name, $vector, "xchg rax, [rsp]", $handler);
    };
}
pub(crate) use exception_entry;

/// `switch` returns here with RSP pointing at a new task's TrapFrame.
#[unsafe(naked)]
pub unsafe extern "C" fn return_to_user() {
    core::arch::naked_asm!(
        "cli", "pop r15", "pop r14", "pop r13", "pop r12", "pop rbp", "pop rbx", "pop r11",
        "pop r10", "pop r9", "pop r8", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rax",
        "iretq",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trap_frame_matches_register_and_iret_stack_order() {
        assert_eq!(core::mem::offset_of!(TrapFrame, r15), 0);
        assert_eq!(core::mem::offset_of!(TrapFrame, rax), 14 * 8);
        assert_eq!(core::mem::offset_of!(TrapFrame, rip), 15 * 8);
        assert_eq!(core::mem::offset_of!(TrapFrame, cs), 16 * 8);
        assert_eq!(core::mem::offset_of!(TrapFrame, rflags), 17 * 8);
        assert_eq!(core::mem::offset_of!(TrapFrame, rsp), 18 * 8);
        assert_eq!(core::mem::offset_of!(TrapFrame, ss), 19 * 8);
        assert_eq!(core::mem::size_of::<TrapFrame>(), 20 * 8);
    }

    #[test]
    fn replacing_user_context_clears_registers_and_sets_iret_state() {
        let mut frame = TrapFrame {
            r15: 1,
            r14: 2,
            r13: 3,
            r12: 4,
            rbp: 5,
            rbx: 6,
            r11: 7,
            r10: 8,
            r9: 9,
            r8: 10,
            rdi: 11,
            rsi: 12,
            rdx: 13,
            rcx: 14,
            rax: 15,
            rip: 16,
            cs: 17,
            rflags: 18,
            rsp: 19,
            ss: 20,
        };

        frame.replace_user_context(0x1234, 0x5678);

        assert_eq!(
            [
                frame.r15, frame.r14, frame.r13, frame.r12, frame.rbp, frame.rbx, frame.r11,
                frame.r10, frame.r9, frame.r8, frame.rdi, frame.rsi, frame.rdx, frame.rcx,
                frame.rax,
            ],
            [0; 15]
        );
        assert_eq!(
            (frame.rip, frame.rsp, frame.rflags),
            (0x1234, 0x5678, 0x202)
        );
        assert_eq!((frame.cs, frame.ss), (17, 20));
    }
}
