// SPDX-License-Identifier: GPL-3.0-only
//! One vendor-specific bulk channel, exclusively owned by the active app.

use core::cell::RefCell;
use cortex_m::{interrupt::Mutex, peripheral::NVIC};
use librecalc_abi::{Error, USB_PACKET_SIZE};
use n0120_hardware::{FAST_CPU_MHZ, UsbBus, initialize_usb, micros, serial_number, usb_powered};
use stm32h7::stm32h725::{self, Interrupt, interrupt};
use usb_device::{
    UsbError,
    bus::{InterfaceNumber, UsbBusAllocator},
    class::UsbClass,
    descriptor::DescriptorWriter,
    device::{StringDescriptors, UsbDevice, UsbDeviceBuilder, UsbDeviceState, UsbVidPid},
    endpoint::{EndpointAddress, EndpointIn, EndpointOut, EndpointType},
};

struct Device {
    usb: UsbDevice<'static, UsbBus>,
    interface: Interface,
    computer: bool,
}

static DEVICE: Mutex<RefCell<Option<Device>>> = Mutex::new(RefCell::new(None));
static mut RECEIVED: Ring<8192> = Ring::new();
static mut SENDING: Ring<4096> = Ring::new();

pub fn init() {
    let memory = cortex_m::singleton!(: [u32; 1024] = [0; 1024]).unwrap();
    let allocator = cortex_m::singleton!(: UsbBusAllocator<UsbBus> = initialize_usb(FAST_CPU_MHZ * 500_000, memory)).unwrap();
    let serial = cortex_m::singleton!(: [u8; 16] = serial_number()).unwrap();
    let interface = Interface {
        number: allocator.interface(),
        input: allocator
            .alloc(
                Some(0x81.into()),
                EndpointType::Bulk,
                USB_PACKET_SIZE as u16,
                0,
            )
            .unwrap(),
        output: allocator
            .alloc(
                Some(0x01.into()),
                EndpointType::Bulk,
                USB_PACKET_SIZE as u16,
                0,
            )
            .unwrap(),
        owner: None,
        received: unsafe { &mut *core::ptr::addr_of_mut!(RECEIVED) },
        sending: unsafe { &mut *core::ptr::addr_of_mut!(SENDING) },
        pending: false,
        resetting: false,
        receiving: false,
    };
    let usb = UsbDeviceBuilder::new(allocator, UsbVidPid(0x0483, 0xA291))
        .strings(&[StringDescriptors::default()
            .manufacturer("LibreCalc")
            .product("LibreCalc Calculator")
            .serial_number(core::str::from_utf8(serial).unwrap())])
        .unwrap()
        .device_release(0x0120)
        .max_packet_size_0(64)
        .unwrap()
        .build();
    let device = Device {
        usb,
        interface,
        computer: false,
    };
    cortex_m::interrupt::free(|cs| DEVICE.borrow(cs).replace(Some(device)));
    unsafe { NVIC::unmask(Interrupt::OTG_HS) };
}

pub fn computer() -> bool {
    cortex_m::interrupt::free(|cs| {
        let mut device = DEVICE.borrow(cs).borrow_mut();
        let Some(device) = device.as_mut() else {
            return false;
        };
        device.computer &= device.present();
        device.computer
    })
}

pub fn read(owner: u32, buffer: &mut [u8]) -> Result<u32, Error> {
    transfer(owner, |interface| {
        let mut length = interface.received.pop(buffer);
        if interface.pending {
            interface.take_packet();
            length += interface.received.pop(&mut buffer[length..]);
        }
        if length == 0 && !buffer.is_empty() {
            return Err(UsbError::WouldBlock);
        }
        Ok(length)
    })
}

pub fn write(owner: u32, buffer: &[u8]) -> Result<u32, Error> {
    transfer(owner, |interface| {
        let length = interface.sending.push(buffer);
        interface.send_packet();
        if length == 0 && !buffer.is_empty() {
            return Err(UsbError::WouldBlock);
        }
        Ok(length)
    })
}

fn transfer(
    owner: u32,
    operation: impl FnOnce(&mut Interface) -> usb_device::Result<usize>,
) -> Result<u32, Error> {
    if owner == 0 {
        return Err(Error::EACCES);
    }
    let result = cortex_m::interrupt::free(|cs| {
        let mut device = DEVICE.borrow(cs).borrow_mut();
        let device = device.as_mut().ok_or(Error::EIO)?;
        if device.interface.owner.is_some_and(|id| id != owner) {
            return Err(Error::EBUSY);
        }
        device.interface.owner = Some(owner);
        if !device.present() {
            return Err(Error::EPIPE);
        }
        if device.interface.resetting || device.usb.state() != UsbDeviceState::Configured {
            return Err(Error::EAGAIN);
        }
        let result = operation(&mut device.interface)
            .map(|length| length as u32)
            .map_err(|error| match error {
                UsbError::WouldBlock => Error::EAGAIN,
                UsbError::BufferOverflow => Error::EMSGSIZE,
                _ => Error::EIO,
            });
        device.update_receiver();
        result
    });
    if matches!(result, Ok(length) if length > 0) {
        crate::power::usb_activity();
    }
    result
}

pub fn release(owner: u32) {
    cortex_m::interrupt::free(|cs| {
        let mut device = DEVICE.borrow(cs).borrow_mut();
        let Some(device) = device
            .as_mut()
            .filter(|device| device.interface.owner == Some(owner))
        else {
            return;
        };
        let registers = unsafe { &*stm32h725::OTG1_HS_DEVICE::ptr() };
        registers.dctl().modify(|_, w| w.sdis().set_bit());
        device.interface.owner = None;
        device.interface.reset();
        // Only a new host reset may make the old endpoint FIFOs usable again.
        device.interface.resetting = true;
        let end = micros() + 3_000;
        while micros() < end {
            core::hint::spin_loop();
        }
        registers.dctl().modify(|_, w| w.sdis().clear_bit());
    });
}

#[interrupt]
fn OTG_HS() {
    cortex_m::interrupt::free(|cs| {
        if let Some(device) = DEVICE.borrow(cs).borrow_mut().as_mut() {
            let registers = unsafe { &*stm32h725::OTG1_HS_DEVICE::ptr() };
            let global = unsafe { &*stm32h725::OTG1_HS_GLOBAL::ptr() };
            // The driver rearms OUT while polling; hold NAK until our buffer state is applied.
            registers.dctl().modify(|_, w| w.sgonak().set_bit());
            let mut timeout = 100_000;
            while registers.dctl().read().gonsts().bit_is_clear() {
                assert!(timeout != 0, "USB OUT NAK timeout");
                timeout -= 1;
            }
            // Drain the FIFO, including the global-NAK status entry, without an unbounded IRQ.
            for _ in 0..32 {
                device.usb.poll(&mut [&mut device.interface]);
                if global.gintsts().read().rxflvl().bit_is_clear() {
                    break;
                }
            }
            device.update_receiver();
            registers.dctl().modify(|_, w| w.cgonak().set_bit());
            device.computer |= matches!(
                device.usb.state(),
                UsbDeviceState::Addressed | UsbDeviceState::Configured
            );
        }
    });
}

impl Device {
    /// Whether a host is attached. Hosts that supply no VBUS, such as an ESP32-S3 acting as a
    /// network bridge, are only seen while configured: unplugging them suspends the bus.
    fn present(&self) -> bool {
        usb_powered() || self.usb.state() == UsbDeviceState::Configured
    }

    fn update_receiver(&mut self) {
        let ready = self.interface.owner.is_some()
            && !self.interface.pending
            && self.interface.received.free() >= USB_PACKET_SIZE
            && !self.interface.resetting
            && self.usb.state() == UsbDeviceState::Configured;
        let registers = unsafe { &*stm32h725::OTG1_HS_DEVICE::ptr() };
        if ready && !self.interface.receiving {
            registers
                .doep1()
                .tsiz()
                .write(|w| unsafe { w.xfrsiz().bits(USB_PACKET_SIZE as u32).pktcnt().bits(1) });
            registers
                .doep1()
                .ctl()
                .modify(|_, w| w.cnak().set_bit().epena().set_bit());
        } else if !ready {
            registers.doep1().ctl().modify(|_, w| w.snak().set_bit());
        }
        self.interface.receiving = ready;
    }
}

struct Interface {
    number: InterfaceNumber,
    input: EndpointIn<'static, UsbBus>,
    output: EndpointOut<'static, UsbBus>,
    owner: Option<u32>,
    received: &'static mut Ring<8192>,
    sending: &'static mut Ring<4096>,
    pending: bool,
    resetting: bool,
    receiving: bool,
}

impl UsbClass<UsbBus> for Interface {
    fn get_configuration_descriptors(
        &self,
        writer: &mut DescriptorWriter,
    ) -> usb_device::Result<()> {
        writer.interface(self.number, 0xFF, 0, 0)?;
        writer.endpoint(&self.input)?;
        writer.endpoint(&self.output)
    }

    fn endpoint_out(&mut self, address: EndpointAddress) {
        if address == self.output.address() {
            self.receiving = false;
            self.pending = true;
            self.take_packet();
        }
    }

    fn endpoint_in_complete(&mut self, address: EndpointAddress) {
        if address == self.input.address() {
            self.send_packet();
        }
    }

    fn reset(&mut self) {
        // The driver keeps its software OUT buffer across a bus reset.
        let _ = self.output.read(&mut [0; USB_PACKET_SIZE]);
        self.received.clear();
        self.sending.clear();
        self.pending = false;
        self.resetting = false;
        self.receiving = false;
    }
}

impl Interface {
    fn take_packet(&mut self) {
        if !self.pending || self.received.free() < USB_PACKET_SIZE {
            return;
        }
        let mut packet = [0; USB_PACKET_SIZE];
        if let Ok(length) = self.output.read(&mut packet) {
            self.received.push(&packet[..length]);
        }
        self.pending = false;
    }

    fn send_packet(&mut self) {
        let mut packet = [0; USB_PACKET_SIZE];
        let length = self.sending.peek(&mut packet);
        if length > 0 && self.input.write(&packet[..length]).is_ok() {
            self.sending.discard(length);
        }
    }
}

struct Ring<const N: usize> {
    bytes: [u8; N],
    start: usize,
    length: usize,
}

impl<const N: usize> Ring<N> {
    const fn new() -> Self {
        Self {
            bytes: [0; N],
            start: 0,
            length: 0,
        }
    }

    fn free(&self) -> usize {
        N - self.length
    }

    fn clear(&mut self) {
        self.start = 0;
        self.length = 0;
    }

    fn push(&mut self, data: &[u8]) -> usize {
        let count = data.len().min(self.free());
        for (index, &byte) in data[..count].iter().enumerate() {
            self.bytes[(self.start + self.length + index) % N] = byte;
        }
        self.length += count;
        count
    }

    fn peek(&self, buffer: &mut [u8]) -> usize {
        let count = buffer.len().min(self.length);
        for (index, byte) in buffer[..count].iter_mut().enumerate() {
            *byte = self.bytes[(self.start + index) % N];
        }
        count
    }

    fn discard(&mut self, count: usize) {
        self.start = (self.start + count) % N;
        self.length -= count;
    }

    fn pop(&mut self, buffer: &mut [u8]) -> usize {
        let count = self.peek(buffer);
        self.discard(count);
        count
    }
}
