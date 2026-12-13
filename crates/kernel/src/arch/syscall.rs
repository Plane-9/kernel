use core::ops::Index;

#[repr(C)]
pub struct Regs {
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
}

impl Regs {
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

impl Index<usize> for Regs {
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
        "cld", // user code may have set DF; Rust assumes it clear
        "mov rdi, rsp",
        "call {dispatch}",
        "pop r15", "pop r14", "pop r13", "pop r12", "pop rbp", "pop rbx",
        "pop r11", "pop r10", "pop r9", "pop r8",
        "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rax",
        "iretq",
        dispatch = sym crate::syscall::dispatch,
    )
}
