// SPDX-License-Identifier: MPL-2.0

//! x87/SSE state of user code. The kernel is built without SSE, so the registers always
//! hold the running task's state and only need saving when it changes.

use core::sync::atomic::{AtomicU32, Ordering};

use x86_64::registers::control::{Cr0, Cr0Flags, Cr4, Cr4Flags};

const DEFAULT_FCW: u16 = 0x037f;
const DEFAULT_MXCSR: u32 = 0x1f80;
const FCW: usize = 0;
const MXCSR: usize = 24;
const MXCSR_MASK: usize = 28;

/// MXCSR bits the CPU accepts; setting any other faults FXRSTOR.
static MXCSR_VALID: AtomicU32 = AtomicU32::new(0xffbf);

/// An FXSAVE image.
#[derive(Clone)]
#[repr(C, align(16))]
pub struct FpuState(pub [u8; 512]);

impl FpuState {
    pub const SIZE: usize = 512;

    pub fn current() -> Self {
        let mut state = Self([0; 512]);
        state.save();
        state
    }

    pub fn save(&mut self) {
        unsafe { core::arch::asm!("fxsave64 [{}]", in(reg) self.0.as_mut_ptr(), options(nostack)) };
    }

    pub fn restore(&self) {
        unsafe { core::arch::asm!("fxrstor64 [{}]", in(reg) self.0.as_ptr(), options(nostack)) };
    }

    /// Makes state that came from user memory safe to restore.
    pub fn sanitize(&mut self) {
        let mxcsr = self.mxcsr() & MXCSR_VALID.load(Ordering::Relaxed);
        self.0[MXCSR..MXCSR + 4].copy_from_slice(&mxcsr.to_le_bytes());
    }

    fn mxcsr(&self) -> u32 {
        u32::from_le_bytes(self.0[MXCSR..MXCSR + 4].try_into().unwrap())
    }
}

impl Default for FpuState {
    fn default() -> Self {
        let mut state = Self([0; 512]);
        state.0[FCW..FCW + 2].copy_from_slice(&DEFAULT_FCW.to_le_bytes());
        state.0[MXCSR..MXCSR + 4].copy_from_slice(&DEFAULT_MXCSR.to_le_bytes());
        state
    }
}

pub fn init() {
    unsafe {
        Cr0::update(|cr0| {
            cr0.remove(Cr0Flags::EMULATE_COPROCESSOR | Cr0Flags::TASK_SWITCHED);
            cr0.insert(Cr0Flags::MONITOR_COPROCESSOR | Cr0Flags::NUMERIC_ERROR);
        });
        Cr4::update(|cr4| cr4.insert(Cr4Flags::OSFXSR | Cr4Flags::OSXMMEXCPT_ENABLE));
        core::arch::asm!("fninit", options(nostack, nomem));
    }
    let probe = FpuState::current();
    let mask = u32::from_le_bytes(probe.0[MXCSR_MASK..MXCSR_MASK + 4].try_into().unwrap());
    if mask != 0 {
        MXCSR_VALID.store(mask, Ordering::Relaxed);
    }
    FpuState::default().restore();
}
