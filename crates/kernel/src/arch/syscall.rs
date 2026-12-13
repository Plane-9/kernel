use core::ops::Index;

#[repr(C)]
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
}
