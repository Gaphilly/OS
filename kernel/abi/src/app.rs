// SPDX-License-Identifier: GPL-3.0-only
use core::{
    alloc::{GlobalAlloc, Layout},
    cell::UnsafeCell,
    ptr::NonNull,
};

pub const APP_MAGIC: u32 = u32::from_le_bytes(*b"LCAP");
pub struct AppAllocator(UnsafeCell<rlsf::Tlsf<'static, u16, u8, 15, 8>>);

unsafe impl Sync for AppAllocator {}

impl AppAllocator {
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Self(UnsafeCell::new(rlsf::Tlsf::new()))
    }
}

const LARGE: usize = 32 * 1024;

unsafe impl GlobalAlloc for AppAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // The heap keeps its pages, so large blocks get their own, which `dealloc` gives back.
        if layout.size() >= LARGE {
            return crate::alloc(layout.size() as u32)
                .map_or(core::ptr::null_mut(), |address| address as *mut u8);
        }
        let heap = unsafe { &mut *self.0.get() };
        if let Some(pointer) = heap.allocate(layout) {
            return pointer.as_ptr();
        }
        let size = (layout.size() * 9 / 8 + layout.align() + 64)
            .next_multiple_of(n0120_hardware::APP_PAGE_SIZE as usize);
        let Ok(address) = crate::alloc(size as u32) else {
            return core::ptr::null_mut();
        };
        let pages = core::ptr::slice_from_raw_parts_mut(address as *mut u8, size);
        unsafe { heap.insert_free_block_ptr(NonNull::new_unchecked(pages)) };
        heap.allocate(layout)
            .map_or(core::ptr::null_mut(), NonNull::as_ptr)
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        if layout.size() >= LARGE {
            let _ = unsafe { crate::free(pointer as u32) };
            return;
        }
        unsafe { (*self.0.get()).deallocate(NonNull::new_unchecked(pointer), layout.align()) }
    }
}

/// The running app's allocator, for the shared libraries, which have no heap of their own: every
/// app keeps a pointer to its table in the first word of its globals (see tools/app.ld).
pub struct HeapTable {
    pub alloc: unsafe fn(Layout) -> *mut u8,
    pub dealloc: unsafe fn(*mut u8, Layout),
}

pub const APP_HEAP: *const &HeapTable = n0120_hardware::AXI_SRAM_START as *const &HeapTable;

#[repr(C)]
pub struct AppHeader {
    pub magic: u32,
    pub schema: u32,
    pub size: u32,
    pub entry: u32,
    pub name: u32,
    pub icon: u32,
    pub icon_size: u32,
    pub ram_size: u32,
    /// Reserved: always 0.
    pub flags: u32,
    pub magic_end: u32,
}

impl AppHeader {
    pub fn address(&self) -> u32 {
        self as *const Self as u32
    }

    pub fn icon(&self) -> u32 {
        if self.icon_size != 0 || self.icon.saturating_add(4) > self.size {
            return 0;
        }
        unsafe { ((self.address() + self.icon) as *const u32).read_unaligned() }
    }

    pub fn name(&self) -> &str {
        let bytes = unsafe {
            core::slice::from_raw_parts(
                (self.address() + self.name) as *const u8,
                (self.size - self.name) as usize,
            )
        };
        let end = bytes
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(bytes.len());
        core::str::from_utf8(&bytes[..end]).unwrap_or("?")
    }
}

/// The header Epsilon's external apps (.nwa) start with; offsets are from the header.
#[repr(C)]
pub struct ExternalAppHeader {
    pub magic: u32,
    pub api_level: u32,
    pub name: u32,
    pub icon_size: u32,
    pub icon: u32,
    pub entry: u32,
    pub size: u32,
    pub magic_end: u32,
}

impl ExternalAppHeader {
    pub fn address(&self) -> u32 {
        self as *const Self as u32
    }

    /// The kernel only lists apps whose name is NUL-terminated within `size`.
    pub fn name(&self) -> &str {
        let bytes = unsafe {
            core::slice::from_raw_parts(
                (self.address() + self.name) as *const u8,
                self.size.saturating_sub(self.name) as usize,
            )
        };
        let end = bytes.iter().position(|&byte| byte == 0).unwrap_or(0);
        core::str::from_utf8(&bytes[..end]).unwrap_or("?")
    }

    /// The icon as Epsilon stores it: a 55 × 56 RGB565 image, LZ4-compressed (block format).
    pub fn icon(&self) -> &'static [u8] {
        let end = self
            .icon
            .checked_add(self.icon_size)
            .filter(|&end| end <= self.size);
        match end {
            Some(_) => unsafe {
                core::slice::from_raw_parts(
                    (self.address() + self.icon) as *const u8,
                    self.icon_size as usize,
                )
            },
            None => &[],
        }
    }
}

pub fn app_name(address: u32) -> &'static str {
    if unsafe { (address as *const u32).read() } == n0120_hardware::NWA_MAGIC {
        unsafe { &*(address as *const ExternalAppHeader) }.name()
    } else {
        unsafe { &*(address as *const AppHeader) }.name()
    }
}

#[macro_export]
macro_rules! app {
    ($name:literal, $main:path, $icon:expr) => {
        #[allow(non_upper_case_globals)]
        #[unsafe(no_mangle)]
        #[unsafe(link_section = ".rodata.app_name")]
        static __app_name: [u8; concat!($name, "\0").len()] =
            *concat!($name, "\0").as_bytes().first_chunk().unwrap();

        #[allow(non_upper_case_globals)]
        #[unsafe(no_mangle)]
        #[unsafe(link_section = ".rodata.app_icon")]
        static __app_icon: u32 = $icon;

        #[allow(non_upper_case_globals)]
        #[unsafe(no_mangle)]
        #[unsafe(link_section = ".rodata.app_flags")]
        static __app_flags: u32 = 0; // reserved

        #[cfg(not(test))]
        #[unsafe(no_mangle)]
        extern "C" fn _start() -> ! {
            $crate::app::start($main)
        }

        #[cfg(not(test))]
        #[panic_handler]
        fn panic(_: &core::panic::PanicInfo) -> ! {
            $crate::app::crash()
        }

        #[cfg(not(test))]
        #[global_allocator]
        static ALLOCATOR: $crate::AppAllocator = $crate::AppAllocator::new();

        #[cfg(not(test))]
        #[allow(non_upper_case_globals)]
        #[unsafe(no_mangle)]
        #[unsafe(link_section = ".data.app_heap")]
        static __app_heap: &$crate::app::HeapTable = &$crate::app::HeapTable {
            alloc: |layout| unsafe { core::alloc::GlobalAlloc::alloc(&ALLOCATOR, layout) },
            dealloc: |pointer, layout| unsafe {
                core::alloc::GlobalAlloc::dealloc(&ALLOCATOR, pointer, layout)
            },
        };
    };
}

pub fn start(main: impl FnOnce() -> u32) -> ! {
    unsafe extern "C" {
        static __data_load: u8;
        static mut __data_start: u8;
        static __data_end: u8;
    }
    unsafe {
        let length = &raw const __data_end as usize - &raw const __data_start as usize;
        core::ptr::copy_nonoverlapping(&raw const __data_load, &raw mut __data_start, length);
    }
    let _ = crate::exit(main());
    crash()
}

#[doc(hidden)]
pub fn crash() -> ! {
    #[cfg(target_os = "none")]
    unsafe {
        core::arch::asm!("udf #0", options(noreturn))
    }
    #[cfg(not(target_os = "none"))]
    panic!("app crashed")
}
