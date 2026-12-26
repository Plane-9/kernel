// SPDX-License-Identifier: MPL-2.0

//! CPU exception handlers.

use x86_64::VirtAddr;
use x86_64::registers::control::Cr2;
use x86_64::structures::idt::{InterruptDescriptorTable, InterruptStackFrame, PageFaultErrorCode};

use crate::arch::syscall::{TrapFrame, exception_entry};
use crate::task;
use crate::{arch::gdt, serial_println};

exception_entry!(divide_error_entry, 0, fault);
exception_entry!(invalid_opcode_entry, 6, fault);
exception_entry!(stack_segment_entry, 12, with_error, fault);
exception_entry!(general_protection_entry, 13, with_error, fault);
exception_entry!(page_fault_entry, 14, with_error, fault);
exception_entry!(x87_entry, 16, fault);
exception_entry!(alignment_check_entry, 17, with_error, fault);
exception_entry!(simd_entry, 19, fault);

/// Handles the exceptions user code can cause: it gets a note, and the kernel panics.
extern "C" fn fault(frame: &mut TrapFrame, error: u64, vector: u64) {
    let (name, note) = match vector {
        0 => ("DIVIDE ERROR (#DE)", "fpe"),
        6 => ("INVALID OPCODE (#UD)", "illegal"),
        12 => ("STACK SEGMENT FAULT (#SS)", "segv"),
        13 => ("GENERAL PROTECTION FAULT (#GP)", "segv"),
        14 => ("PAGE FAULT (#PF)", "segv"),
        16 => ("x87 FLOATING POINT (#MF)", "fpe"),
        17 => ("ALIGNMENT CHECK (#AC)", "bus"),
        _ => ("SIMD FLOATING POINT (#XM)", "fpe"),
    };
    if frame.cs & 3 == 3 {
        task::note::fault(frame, note);
        return;
    }
    if vector == 14 {
        serial_println!(
            "accessed address {:#x}, {:?}",
            Cr2::read_raw(),
            PageFaultErrorCode::from_bits_truncate(error)
        );
    }
    panic!(
        "EXCEPTION: {name}, error code {error:#x}, rip {:#x}, rsp {:#x}, rflags {:#x}, cr2 {:#x}",
        frame.rip,
        frame.rsp,
        frame.rflags,
        Cr2::read_raw()
    );
}

pub(super) fn register_handlers(idt: &mut InterruptDescriptorTable) {
    let at = |entry: extern "C" fn()| VirtAddr::new(entry as *const () as u64);
    // SAFETY: each entry matches the frame of its exception, with or without an error code.
    unsafe {
        idt.divide_error.set_handler_addr(at(divide_error_entry));
        idt.invalid_opcode
            .set_handler_addr(at(invalid_opcode_entry));
        idt.stack_segment_fault
            .set_handler_addr(at(stack_segment_entry));
        idt.general_protection_fault
            .set_handler_addr(at(general_protection_entry));
        idt.page_fault.set_handler_addr(at(page_fault_entry));
        idt.x87_floating_point.set_handler_addr(at(x87_entry));
        idt.alignment_check
            .set_handler_addr(at(alignment_check_entry));
        idt.simd_floating_point.set_handler_addr(at(simd_entry));
    }
    idt.debug.set_handler_fn(debug_handler);
    idt.non_maskable_interrupt.set_handler_fn(nmi_handler);
    idt.breakpoint.set_handler_fn(breakpoint_handler);
    idt.overflow.set_handler_fn(overflow_handler);
    idt.bound_range_exceeded
        .set_handler_fn(bound_range_exceeded_handler);
    idt.device_not_available
        .set_handler_fn(device_not_available_handler);
    unsafe {
        idt.double_fault
            .set_handler_fn(double_fault_handler)
            .set_stack_index(gdt::DOUBLE_FAULT_IST_INDEX);
    }
    idt.invalid_tss.set_handler_fn(invalid_tss_handler);
    idt.segment_not_present
        .set_handler_fn(segment_not_present_handler);
    idt.machine_check.set_handler_fn(machine_check_handler);
    idt.virtualization.set_handler_fn(virtualization_handler);
    idt.cp_protection_exception
        .set_handler_fn(cp_protection_handler);
    idt.hv_injection_exception
        .set_handler_fn(hv_injection_handler);
    idt.vmm_communication_exception
        .set_handler_fn(vmm_communication_handler);
    idt.security_exception
        .set_handler_fn(security_exception_handler);
}

extern "x86-interrupt" fn debug_handler(stack_frame: InterruptStackFrame) {
    serial_println!("EXCEPTION: DEBUG (#DB)\n{:#?}", stack_frame);
}

extern "x86-interrupt" fn nmi_handler(stack_frame: InterruptStackFrame) {
    panic!("EXCEPTION: NON-MASKABLE INTERRUPT\n{:#?}", stack_frame);
}

extern "x86-interrupt" fn breakpoint_handler(stack_frame: InterruptStackFrame) {
    // Breakpoints are recoverable: log and resume.
    serial_println!("EXCEPTION: BREAKPOINT (#BP)\n{:#?}", stack_frame);
}

extern "x86-interrupt" fn overflow_handler(stack_frame: InterruptStackFrame) {
    panic!("EXCEPTION: OVERFLOW (#OF)\n{:#?}", stack_frame);
}

extern "x86-interrupt" fn bound_range_exceeded_handler(stack_frame: InterruptStackFrame) {
    panic!("EXCEPTION: BOUND RANGE EXCEEDED (#BR)\n{:#?}", stack_frame);
}

extern "x86-interrupt" fn device_not_available_handler(stack_frame: InterruptStackFrame) {
    panic!("EXCEPTION: DEVICE NOT AVAILABLE (#NM)\n{:#?}", stack_frame);
}

extern "x86-interrupt" fn double_fault_handler(
    stack_frame: InterruptStackFrame,
    error_code: u64,
) -> ! {
    panic!(
        "EXCEPTION: DOUBLE FAULT (#DF), error code {:#x}\n{:#?}",
        error_code, stack_frame
    );
}

extern "x86-interrupt" fn invalid_tss_handler(stack_frame: InterruptStackFrame, error_code: u64) {
    panic!(
        "EXCEPTION: INVALID TSS (#TS), selector error code {:#x}\n{:#?}",
        error_code, stack_frame
    );
}

extern "x86-interrupt" fn segment_not_present_handler(
    stack_frame: InterruptStackFrame,
    error_code: u64,
) {
    panic!(
        "EXCEPTION: SEGMENT NOT PRESENT (#NP), selector error code {:#x}\n{:#?}",
        error_code, stack_frame
    );
}

extern "x86-interrupt" fn machine_check_handler(stack_frame: InterruptStackFrame) -> ! {
    panic!("EXCEPTION: MACHINE CHECK (#MC)\n{:#?}", stack_frame);
}

extern "x86-interrupt" fn virtualization_handler(stack_frame: InterruptStackFrame) {
    panic!("EXCEPTION: VIRTUALIZATION (#VE)\n{:#?}", stack_frame);
}

extern "x86-interrupt" fn cp_protection_handler(stack_frame: InterruptStackFrame, error_code: u64) {
    panic!(
        "EXCEPTION: CONTROL PROTECTION (#CP), error code {:#x}\n{:#?}",
        error_code, stack_frame
    );
}

extern "x86-interrupt" fn hv_injection_handler(stack_frame: InterruptStackFrame) {
    panic!("EXCEPTION: HYPERVISOR INJECTION (#HV)\n{:#?}", stack_frame);
}

extern "x86-interrupt" fn vmm_communication_handler(
    stack_frame: InterruptStackFrame,
    error_code: u64,
) {
    panic!(
        "EXCEPTION: VMM COMMUNICATION (#VC), error code {:#x}\n{:#?}",
        error_code, stack_frame
    );
}

extern "x86-interrupt" fn security_exception_handler(
    stack_frame: InterruptStackFrame,
    error_code: u64,
) {
    panic!(
        "EXCEPTION: SECURITY EXCEPTION (#SX), error code {:#x}\n{:#?}",
        error_code, stack_frame
    );
}
