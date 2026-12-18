// SPDX-License-Identifier: MPL-2.0

//! 8253/8254 Programmable Interval Timer.

use x86_64::instructions::port::Port;
use x86_64::{PrivilegeLevel, structures::idt::InterruptStackFrame};

use crate::{
    arch::interrupts::{self, Irq},
    task,
};

/// Frequency of the PIT's input clock, in Hz.
const BASE_FREQUENCY_HZ: u32 = 1_193_182;

/// Requested tick rate, in Hz.
pub const FREQUENCY_HZ: u32 = 1000;

/// Value loaded into channel 0. The input clock is divided by it, so the real
/// rate is `BASE_FREQUENCY_HZ / DIVISOR` (about 1000.15 Hz for 1000 Hz).
pub const DIVISOR: u16 = {
    let divisor = (BASE_FREQUENCY_HZ + FREQUENCY_HZ / 2) / FREQUENCY_HZ;
    assert!(
        divisor >= 1 && divisor <= u16::MAX as u32,
        "PIT frequency out of range"
    );
    divisor as u16
};

/// Length of one tick in nanoseconds, from the real divisor rather than the
/// requested frequency, so time computed from ticks does not drift.
pub const TICK_NANOS: u64 = DIVISOR as u64 * 1_000_000_000 / BASE_FREQUENCY_HZ as u64;

/// Channel 0 data port.
const CHANNEL0_DATA_PORT: u16 = 0x40;
/// Mode/command register (write only).
const COMMAND_PORT: u16 = 0x43;

/// Channel 0 | access lobyte/hibyte | mode 2 (rate generator) | binary.
const CHANNEL0_RATE_GENERATOR: u8 = 0b00_11_010_0;

/// Programs channel 0 to fire IRQ0 at [`FREQUENCY_HZ`].
pub fn init() {
    let mut command: Port<u8> = Port::new(COMMAND_PORT);
    let mut data: Port<u8> = Port::new(CHANNEL0_DATA_PORT);
    let [low, high] = DIVISOR.to_le_bytes();

    // The low/high byte pair must not be split by an interrupt.
    x86_64::instructions::interrupts::without_interrupts(|| unsafe {
        command.write(CHANNEL0_RATE_GENERATOR);
        data.write(low);
        data.write(high);
    });
}

pub(crate) extern "x86-interrupt" fn handler(stack_frame: InterruptStackFrame) {
    time::tick();
    task::wake_expired();

    interrupts::end_of_interrupt(Irq::Timer);
    task::preempt();
    if stack_frame.code_segment.rpl() == PrivilegeLevel::Ring3 {
        task::exit_if_killed();
    }
}
