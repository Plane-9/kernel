// SPDX-License-Identifier: MPL-2.0

use core::{cell::UnsafeCell, ptr::addr_of_mut};

use lazy_static::lazy_static;
use x86_64::structures::gdt::SegmentSelector;
use x86_64::{
    VirtAddr,
    structures::{
        gdt::{Descriptor, GlobalDescriptorTable},
        tss::TaskStateSegment,
    },
};

pub const DOUBLE_FAULT_IST_INDEX: u16 = 0;

/// The CPU reads the TSS from memory, so `rsp0` is rewritten in place on every task switch.
struct Tss(UnsafeCell<TaskStateSegment>);

// Single CPU: only written with interrupts off.
unsafe impl Sync for Tss {}

static TSS: Tss = Tss(UnsafeCell::new(TaskStateSegment::new()));

fn init_tss() {
    const STACK_SIZE: usize = 4096 * 5;
    static mut STACK: [u8; STACK_SIZE] = [0; STACK_SIZE];

    let stack_end = VirtAddr::from_ptr(&raw const STACK) + STACK_SIZE as u64;
    unsafe {
        let ist = addr_of_mut!((*TSS.0.get()).interrupt_stack_table);
        let mut table = ist.read_unaligned();
        table[DOUBLE_FAULT_IST_INDEX as usize] = stack_end;
        ist.write_unaligned(table);
    }
}

/// Sets the stack the CPU switches to on an interrupt or syscall from ring 3.
/// Call with interrupts off.
pub fn set_kernel_stack(top: u64) {
    unsafe {
        let rsp = addr_of_mut!((*TSS.0.get()).privilege_stack_table);
        let mut table = rsp.read_unaligned();
        table[0] = VirtAddr::new(top);
        rsp.write_unaligned(table);
    }
}

lazy_static! {
    static ref GDT: (GlobalDescriptorTable, Selectors) = {
        let mut gdt = GlobalDescriptorTable::new();
        let code_selector = gdt.append(Descriptor::kernel_code_segment());
        let data_selector = gdt.append(Descriptor::kernel_data_segment());
        // SAFETY: TSS is a static, valid for as long as the GDT.
        let tss_selector = gdt.append(unsafe { Descriptor::tss_segment_unchecked(TSS.0.get()) });

        let user_data_selector = gdt.append(Descriptor::user_data_segment());
        let user_code_selector = gdt.append(Descriptor::user_code_segment());
        (
            gdt,
            Selectors {
                code_selector,
                data_selector,
                tss_selector,
                user_data_selector,
                user_code_selector,
            },
        )
    };
}

struct Selectors {
    code_selector: SegmentSelector,
    data_selector: SegmentSelector,
    tss_selector: SegmentSelector,
    user_data_selector: SegmentSelector,
    user_code_selector: SegmentSelector,
}

pub fn init() {
    use x86_64::instructions::segmentation::{CS, DS, ES, SS, Segment};
    use x86_64::instructions::tables::load_tss;

    init_tss();
    GDT.0.load();
    unsafe {
        CS::set_reg(GDT.1.code_selector);
        SS::set_reg(GDT.1.data_selector);
        DS::set_reg(GDT.1.data_selector);
        ES::set_reg(GDT.1.data_selector);
        load_tss(GDT.1.tss_selector);
    }
}

pub fn user_selectors() -> (SegmentSelector, SegmentSelector) {
    (GDT.1.user_code_selector, GDT.1.user_data_selector)
}
