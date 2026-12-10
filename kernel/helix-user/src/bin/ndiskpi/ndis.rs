//! What a driver asks of NDIS.SYS (69 of NetKVM's 100 imports): NDIS 6 as a miniport sees it, for
//! one adapter, one thread and no interrupts. ndiskpi is the NDIS that loads the driver, starts it
//! on its card, and passes frames between it and `net`:
//! - DriverEntry registers the miniport (and NetKVM its control device and its protocol, which must
//!   succeed and are never used: nothing binds to the protocol);
//! - the card is given as resources: each memory BAR, mapped already, at the address the firmware
//!   gave it, and a line interrupt (never raised: the ISR and the DPC are called each pass);
//! - MiniportInitializeEx, MiniportRestart, and the packet filter (OID_GEN_CURRENT_PACKET_FILTER),
//!   without which the driver drops every frame it receives;
//! - from then on, each pass: the time on the page Windows shares with drivers, the ISR and its DPC,
//!   the DPCs and work items the driver queued, and the frames (bridge.rs). What the driver indicates
//!   or completes while ndiskpi is calling it is kept, and dealt with when that call returns.
//!
//! Its configuration is answered as a host that wants the plain path: no lazy filling of receive
//! buffers (FastInit 0: no thread of its own), no RSS, RSC or USO; every other keyword is not
//! there, and the driver keeps its default. NDIS is 6.30 to it.

use alloc::collections::VecDeque;
use alloc::format;
use alloc::vec::Vec;
use core::cell::UnsafeCell;

use helix_user::net as protocol;
use ndiskpi::layout::{
    cm_partial_resource_descriptor as cmd, cm_partial_resource_list as cml, driver_object, mdl,
    ndis_configuration_parameter as cfg, ndis_device_object_attributes as doa, ndis_link_state,
    ndis_miniport_adapter_general_attributes as general, ndis_miniport_adapter_registration_attributes as registration,
    ndis_miniport_driver_characteristics as mdc, ndis_miniport_init_parameters as init,
    ndis_miniport_interrupt_characteristics as mic, ndis_miniport_restart_parameters, ndis_object_header as oh,
    ndis_oid_request as oid, ndis_sg_dma_description as sgd, ndis_status_indication as status, net_buffer as nb,
    net_buffer_list as nbl, net_buffer_list_pool_parameters as pool, scatter_gather_element as sge,
    scatter_gather_list as sgl, unicode_string as us,
};

use super::bridge::{self, Bridge};
use super::util::{self, NDIS_STATUS_FAILURE, NDIS_STATUS_PENDING, NDIS_STATUS_RESOURCES, NDIS_STATUS_SUCCESS};
use super::world::{self, fail, r8, r16, r32, r64, say, state, w8, w16, w32, w64};

/// The NDIS objects' types, as their headers say.
const TYPE_REGISTRATION: u8 = 0x9e;
const TYPE_GENERAL: u8 = 0x9f;
const TYPE_OID_REQUEST: u8 = 0x96;
/// The restart's parameters (NetKVM does not read them): NDIS_OBJECT_TYPE_DEFAULT.
const TYPE_RESTART_PARAMETERS: u8 = 0x80;
const TYPE_INIT_PARAMETERS: u8 = 0x81;
/// NDIS_STATUS_LINK_STATE, and NDIS_LINK_STATE's MediaConnectState for "connected".
const STATUS_LINK_STATE: u32 = 0x4001_0017;
const CONNECTED: u32 = 1;
/// OID_GEN_CURRENT_PACKET_FILTER, and what it is set to: directed, multicast, broadcast.
const OID_GEN_CURRENT_PACKET_FILTER: u32 = 0x0001_010e;
const FILTER: u32 = 0x1 | 0x2 | 0x8;
const REQUEST_SET: u32 = 1; // NdisRequestSetInformation
/// The resources: CmResourceTypeInterrupt, CmResourceTypeMemory.
const RESOURCE_INTERRUPT: u8 = 2;
const RESOURCE_MEMORY: u8 = 3;
/// NDIS_CONNECT_LINE_BASED: the interrupt ndiskpi gives the driver.
const LINE_BASED: u32 = 1;
/// The PCI configuration space, for NdisMGetBusData (PCI_WHICHSPACE_CONFIG, wdm.h's 0).
const PCI_WHICHSPACE_CONFIG: u32 = 0;
/// The entries of a scatter-gather list ndiskpi makes: as many as 64 KiB in pages, and one.
const SG_ELEMENTS: u64 = 18;
/// The page Windows shares with drivers (memory::WINDOWS_SHARED_PAGE), and its SystemTime.
const SHARED_DATA: u64 = 0xffff_f780_0000_0000;
const SYSTEM_TIME: u64 = 0x14;
/// 1970 in Windows's time (100 ns since 1601).
const UNIX_EPOCH: u64 = 116_444_736_000_000_000;

/// The kernel's control channel (FAIL_AFTER).
const CONTROL: u64 = 2;

/// What NDIS keeps of the driver and its adapter.
pub struct Ndis {
    /// The miniport's characteristics, as it registered them.
    chars: [u64; mdc::SIZE / 8],
    driver_handle: u64,
    /// MiniportAdapterHandle: what NDIS calls the adapter. MiniportAdapterContext: what the driver
    /// does (its registration attributes).
    adapter_handle: u64,
    context: u64,
    /// The interrupt: the driver's context and handlers.
    interrupt_context: u64,
    isr: u64,
    dpc: u64,
    /// DPCs the driver asked for (NdisMQueueDpcEx): their contexts.
    dpcs: VecDeque<u64>,
    /// Scatter-gather DMA: the handler that takes a list.
    process_sg_list: u64,
    /// The card, as the driver said it: its address and whether it has its link.
    mac: [u8; 6],
    link: bool,
    /// Lists the driver indicated, with whether to give them back; and lists of ndiskpi's it
    /// completed: dealt with when the call into the driver returns.
    indicated: Vec<(u64, bool)>,
    completed: Vec<u64>,
    /// An OID the driver pends: its status when it completes it.
    oid_status: Option<i32>,
    bridge: Option<Bridge>,
    /// The handle ndiskpi's own lists come from (a protocol's, not the miniport's: NetKVM treats
    /// lists from its own handle as its own).
    source: u64,
    /// The receive throttle the DPC is given each time.
    throttle: u64,
    /// Inside a pass: a wait inside it does not run another.
    passing: bool,
    started: bool,
    frames_in: u64,
}

struct Cell(UnsafeCell<Option<Ndis>>);
unsafe impl Sync for Cell {}
static NDIS: Cell = Cell(UnsafeCell::new(None));

fn ndis() -> &'static mut Ndis {
    unsafe { (*NDIS.0.get()).as_mut() }.unwrap_or_else(|| fail("NDIS is not there yet"))
}

/// A handle: a small block of ndiskpi's own, never given back (the driver only passes it on).
fn handle(name: &str) -> u64 {
    let h = world::allocate(64, 16);
    if h == 0 {
        fail(&format!("no memory for {name}"));
    }
    h
}

// ---- The driver: DriverEntry, and what it registers.

/// The driver's DriverEntry, with its DRIVER_OBJECT and registry path: what it gives back.
pub fn driver_entry(entry: extern "win64" fn(u64, u64) -> i32) -> i32 {
    unsafe {
        *NDIS.0.get() = Some(Ndis {
            chars: [0; mdc::SIZE / 8],
            driver_handle: 0,
            adapter_handle: 0,
            context: 0,
            interrupt_context: 0,
            isr: 0,
            dpc: 0,
            dpcs: VecDeque::new(),
            process_sg_list: 0,
            mac: [0; 6],
            link: false,
            indicated: Vec::new(),
            completed: Vec::new(),
            oid_status: None,
            bridge: None,
            source: 0,
            throttle: 0,
            passing: false,
            started: false,
            frames_in: 0,
        })
    };
    let n = ndis();
    n.source = handle("the protocol's handle");
    n.throttle = handle("the throttle");
    let object = world::allocate(driver_object::SIZE as u64, 16);
    let extension = world::allocate(64, 16);
    w16(object + driver_object::TYPE as u64, 4); // IO_TYPE_DRIVER
    w16(object + driver_object::SIZE_FIELD as u64, driver_object::SIZE as u16);
    w64(object + driver_object::DRIVER_EXTENSION as u64, extension);
    w64(extension, object);
    let path = unicode("\\Registry\\Machine\\System\\CurrentControlSet\\Services\\netkvm");
    entry(object, path)
}

/// A UNICODE_STRING of ndiskpi's own.
fn unicode(text: &str) -> u64 {
    let s = world::allocate(us::SIZE as u64, 16);
    let buffer = world::allocate(text.len() as u64 * 2 + 2, 16);
    for (i, c) in text.bytes().enumerate() {
        w16(buffer + i as u64 * 2, c as u16);
    }
    w16(s + us::LENGTH as u64, text.len() as u16 * 2);
    w16(s + us::MAXIMUM_LENGTH as u64, text.len() as u16 * 2 + 2);
    w64(s + us::BUFFER as u64, buffer);
    s
}

extern "win64" fn register_miniport_driver(_object: u64, _path: u64, _context: u64, chars: u64, out: u64) -> i32 {
    let n = ndis();
    for (i, word) in n.chars.iter_mut().enumerate() {
        *word = r64(chars + i as u64 * 8);
    }
    let size = r16(chars + oh::SIZE_FIELD as u64) as usize;
    n.driver_handle = handle("the driver's handle");
    w64(out, n.driver_handle);
    say(&format!(
        "the driver registers a miniport of NDIS {}.{} (its characteristics: revision {}, {size} bytes)",
        r8(chars + mdc::MAJOR_NDIS_VERSION as u64),
        r8(chars + mdc::MINOR_NDIS_VERSION as u64),
        r8(chars + oh::REVISION as u64)
    ));
    NDIS_STATUS_SUCCESS
}

fn handler(offset: usize) -> u64 {
    ndis().chars[offset / 8]
}

extern "win64" fn nothing_to_undo(_handle: u64) {}

extern "win64" fn set_optional_handlers(_handle: u64, _handlers: u64) -> i32 {
    NDIS_STATUS_SUCCESS
}

/// NDIS 6.30, as NdisGetVersion gives it: the driver then registers 6.30 and uses no structure of a
/// later revision.
extern "win64" fn get_version() -> u32 {
    0x0006_001e
}

extern "win64" fn register_device_ex(_handle: u64, attributes: u64, device: u64, device_handle: u64) -> i32 {
    let extension_size = r32(attributes + doa::EXTENSION_SIZE as u64) as u64;
    // A device object nobody sends anything to (opaque to the driver), and after it the extension
    // NDIS keeps for the driver.
    let object = world::allocate(DEVICE_OBJECT + extension_size, 16);
    w64(device, object);
    w64(device_handle, handle("the device's handle"));
    say(&format!(
        "the driver registers {} (a device nothing opens)",
        world::unicode(r64(attributes + doa::DEVICE_NAME as u64))
    ));
    NDIS_STATUS_SUCCESS
}

extern "win64" fn get_device_reserved_extension(object: u64) -> u64 {
    object + DEVICE_OBJECT
}

/// The bytes of ndiskpi's device object before the driver's extension.
const DEVICE_OBJECT: u64 = 64;

extern "win64" fn register_protocol_driver(_context: u64, _chars: u64, out: u64) -> i32 {
    w64(out, handle("the protocol's handle"));
    say("the driver registers its protocol (nothing will bind to it)");
    NDIS_STATUS_SUCCESS
}

// ---- Configuration.

/// What ndiskpi answers, by keyword (any case): the plain path.
fn configured(keyword: &str) -> Option<u32> {
    match keyword.to_ascii_lowercase().as_str() {
        "fastinit" | "*rss" | "*rscipv4" | "*rscipv6" | "*usoipv4" | "*usoipv6" => Some(0),
        _ => None,
    }
}

extern "win64" fn open_configuration_ex(_object: u64, out: u64) -> i32 {
    w64(out, handle("the configuration"));
    NDIS_STATUS_SUCCESS
}

extern "win64" fn open_configuration_key_by_name(status: u64, _handle: u64, _name: u64, out: u64) {
    w64(out, 0);
    w32(status, NDIS_STATUS_FAILURE as u32);
}

extern "win64" fn read_configuration(status: u64, value: u64, _handle: u64, keyword: u64, _kind: u32) {
    let name = world::unicode(keyword);
    match configured(&name) {
        Some(v) => {
            let p = world::allocate(cfg::SIZE as u64, 16);
            w32(p + cfg::PARAMETER_TYPE as u64, 0); // NdisParameterInteger
            w32(p + cfg::PARAMETER_DATA_INTEGER_DATA as u64, v);
            w64(value, p);
            w32(status, NDIS_STATUS_SUCCESS as u32);
        }
        None => {
            w64(value, 0);
            w32(status, NDIS_STATUS_FAILURE as u32);
        }
    }
}

extern "win64" fn close_configuration(_handle: u64) {}

extern "win64" fn read_network_address(status: u64, _address: u64, length: u64, _handle: u64) {
    w32(length, 0);
    w32(status, NDIS_STATUS_FAILURE as u32);
}

// ---- The card: its configuration space, its BARs, its interrupt.

extern "win64" fn get_bus_data(_handle: u64, space: u32, offset: u32, buffer: u64, length: u32) -> u32 {
    if space != PCI_WHICHSPACE_CONFIG {
        return 0;
    }
    let config = &state().config;
    let n = (length as usize).min(256usize.saturating_sub(offset as usize));
    for i in 0..n {
        w8(buffer + i as u64, config[offset as usize + i]);
    }
    n as u32
}

/// The memory BARs of the card, mapped: number, physical address, where, length.
fn map_bars() {
    let s = state();
    let mut bar = 0;
    while bar < 6 {
        let at = 0x10 + bar * 4;
        let low = u32::from_le_bytes(s.config[at..at + 4].try_into().unwrap());
        let wide = low & 1 == 0 && (low >> 1) & 3 == 2;
        let step = if wide { 2 } else { 1 };
        if low & 1 != 0 || low & !0xf == 0 && !wide {
            bar += step;
            continue;
        }
        let high = if wide { u32::from_le_bytes(s.config[at + 4..at + 8].try_into().unwrap()) } else { 0 };
        let base = (high as u64) << 32 | (low & !0xf) as u64;
        let va = s.mmio_next;
        let size = helix_user::map_device(world::DEVICE, bar as u64, va);
        if size > 0 {
            s.bars.push((bar as u8, base, va, size as u64));
            s.mmio_next += (size as u64).next_multiple_of(world::PAGE) + world::PAGE; // a page left after each
        }
        bar += step;
    }
}

extern "win64" fn map_io_space(out: u64, _handle: u64, physical: u64, length: u32) -> i32 {
    for &(_, base, va, size) in &state().bars {
        if physical >= base && physical + length as u64 <= base + size {
            w64(out, va + (physical - base));
            return NDIS_STATUS_SUCCESS;
        }
    }
    say(&format!("the driver maps {physical:#x} ({length} bytes), which is none of its card's"));
    w64(out, 0);
    NDIS_STATUS_RESOURCES
}

extern "win64" fn unmap_io_space(_handle: u64, _va: u64, _length: u32) {}

extern "win64" fn register_interrupt_ex(_handle: u64, context: u64, chars: u64, out: u64) -> i32 {
    let n = ndis();
    n.interrupt_context = context;
    n.isr = r64(chars + mic::INTERRUPT_HANDLER as u64);
    n.dpc = r64(chars + mic::INTERRUPT_DPC_HANDLER as u64);
    w32(chars + mic::INTERRUPT_TYPE as u64, LINE_BASED);
    w64(chars + mic::MESSAGE_INFO_TABLE as u64, 0);
    w64(out, handle("the interrupt"));
    NDIS_STATUS_SUCCESS
}

extern "win64" fn synchronize_with_interrupt_ex(_handle: u64, _message: u32, function: u64, context: u64) -> u8 {
    let f: extern "win64" fn(u64) -> u8 = unsafe { core::mem::transmute(function) };
    f(context)
}

extern "win64" fn queue_dpc_ex(_handle: u64, _message: u32, _processors: u64, context: u64) -> u64 {
    ndis().dpcs.push_back(context);
    1
}

// ---- DMA.

extern "win64" fn register_scatter_gather_dma(_handle: u64, description: u64, out: u64) -> i32 {
    ndis().process_sg_list = r64(description + sgd::PROCESS_SG_LIST_HANDLER as u64);
    w32(
        description + sgd::SCATTER_GATHER_LIST_SIZE as u64,
        (sgl::ELEMENTS as u64 + SG_ELEMENTS * sge::SIZE as u64) as u32,
    );
    w64(out, handle("the DMA"));
    NDIS_STATUS_SUCCESS
}

extern "win64" fn allocate_shared_memory(_handle: u64, length: u32, _cached: u8, va: u64, pa: u64) {
    match world::dma(length as u64) {
        Some((at, physical)) => {
            world::zero(at, (length as u64).next_multiple_of(world::PAGE));
            w64(va, at);
            w64(pa, physical);
        }
        None => {
            say(&format!("no DMA memory for {length} bytes the driver asks for"));
            w64(va, 0);
            w64(pa, 0);
        }
    }
}

extern "win64" fn free_shared_memory(_handle: u64, _length: u32, _cached: u8, _va: u64, _pa: u64) {}

/// The scatter-gather list of a NET_BUFFER: its bytes, MDL after MDL from the start of its chain
/// (ndiskpi's lists start at byte 0), by runs of physical memory; given to the driver's handler
/// before this returns.
extern "win64" fn allocate_net_buffer_sg_list(
    _dma: u64,
    one: u64,
    context: u64,
    _flags: u32,
    _buffer: u64,
    _size: u32,
) -> i32 {
    let list = world::allocate(sgl::ELEMENTS as u64 + SG_ELEMENTS * sge::SIZE as u64, 16);
    let mut count = 0u64;
    let mut left = r64(one + nb::DATA_LENGTH as u64) + r32(one + nb::DATA_OFFSET as u64) as u64;
    let mut m = r64(one + nb::MDL_CHAIN as u64);
    while left > 0 && m != 0 {
        let mut at = r64(m + mdl::MAPPED_SYSTEM_VA as u64);
        let mut len = (r32(m + mdl::BYTE_COUNT as u64) as u64).min(left);
        left -= len;
        while len > 0 {
            let Some(physical) = world::physical(at) else {
                world::free(list);
                return NDIS_STATUS_FAILURE;
            };
            let piece = len.min(world::PAGE - (at & 0xfff));
            let previous = list + sgl::ELEMENTS as u64 + count.saturating_sub(1) * sge::SIZE as u64;
            if count > 0 && r64(previous + sge::ADDRESS as u64) + r32(previous + sge::LENGTH as u64) as u64 == physical
            {
                w32(previous + sge::LENGTH as u64, r32(previous + sge::LENGTH as u64) + piece as u32);
            } else {
                if count == SG_ELEMENTS {
                    world::free(list);
                    return NDIS_STATUS_RESOURCES;
                }
                let e = list + sgl::ELEMENTS as u64 + count * sge::SIZE as u64;
                w64(e + sge::ADDRESS as u64, physical);
                w32(e + sge::LENGTH as u64, piece as u32);
                w64(e + sge::RESERVED as u64, 0);
                count += 1;
            }
            at += piece;
            len -= piece;
        }
        m = r64(m + mdl::NEXT as u64);
    }
    w32(list + sgl::NUMBER_OF_ELEMENTS as u64, count as u32);
    let process: extern "win64" fn(u64, u64, u64, u64) = unsafe { core::mem::transmute(ndis().process_sg_list) };
    process(0, 0, list, context);
    NDIS_STATUS_SUCCESS
}

extern "win64" fn free_net_buffer_sg_list(_dma: u64, list: u64, _one: u64) {
    world::free(list);
}

// ---- Lists: pools, and lists of one NET_BUFFER.

extern "win64" fn allocate_net_buffer_list_pool(_handle: u64, parameters: u64) -> u64 {
    let p = handle("a pool");
    w16(p, r16(parameters + pool::CONTEXT_SIZE as u64));
    p
}

/// A NET_BUFFER_LIST with its one NET_BUFFER (and room for its context, before the list), over
/// `chain`, its data from `offset`, `length` bytes.
extern "win64" fn allocate_net_buffer_and_net_buffer_list(
    from: u64,
    _context_size: u16,
    _backfill: u16,
    chain: u64,
    offset: u32,
    length: u64,
) -> u64 {
    let list = world::allocate(bridge::NBL_BYTES + nb::SIZE as u64, 16);
    if list == 0 {
        return 0;
    }
    let one = list + bridge::NBL_BYTES;
    w64(list + nbl::FIRST_NET_BUFFER as u64, one);
    w64(list + nbl::NDIS_POOL_HANDLE as u64, from);
    w64(one + nb::NDIS_POOL_HANDLE as u64, from);
    w64(one + nb::MDL_CHAIN as u64, chain);
    // The current MDL and the offset into it, where the data starts.
    let (mut m, mut into) = (chain, offset as u64);
    while m != 0 && into >= r32(m + mdl::BYTE_COUNT as u64) as u64 && r64(m + mdl::NEXT as u64) != 0 {
        into -= r32(m + mdl::BYTE_COUNT as u64) as u64;
        m = r64(m + mdl::NEXT as u64);
    }
    w64(one + nb::CURRENT_MDL as u64, m);
    w32(one + nb::CURRENT_MDL_OFFSET as u64, into as u32);
    w32(one + nb::DATA_OFFSET as u64, offset);
    w64(one + nb::DATA_LENGTH as u64, length);
    list
}

extern "win64" fn free_net_buffer_list_pool(p: u64) {
    world::free(p);
}

extern "win64" fn free_net_buffer_list(list: u64) {
    world::free(list);
}

// ---- What the driver tells NDIS.

extern "win64" fn set_miniport_attributes(_handle: u64, attributes: u64) -> i32 {
    let n = ndis();
    match r8(attributes + oh::TYPE as u64) {
        TYPE_REGISTRATION => {
            n.context = r64(attributes + registration::MINIPORT_ADAPTER_CONTEXT as u64);
        }
        TYPE_GENERAL => {
            let length = r16(attributes + general::MAC_ADDRESS_LENGTH as u64);
            for (i, byte) in n.mac.iter_mut().enumerate() {
                *byte = r8(attributes + general::CURRENT_MAC_ADDRESS as u64 + i as u64);
            }
            n.link = r32(attributes + general::MEDIA_CONNECT_STATE as u64) == CONNECTED;
            say(&format!(
                "the card's address is {} ({length} bytes), its MTU {}, its link {}",
                mac(&n.mac),
                r32(attributes + general::MTU_SIZE as u64),
                if n.link { "up" } else { "down" }
            ));
        }
        _ => {} // offloads, and the rest: ndiskpi asks for none
    }
    NDIS_STATUS_SUCCESS
}

fn mac(m: &[u8; 6]) -> alloc::string::String {
    format!("{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}", m[0], m[1], m[2], m[3], m[4], m[5])
}

extern "win64" fn indicate_status_ex(_handle: u64, indication: u64) {
    let code = r32(indication + status::STATUS_CODE as u64);
    if code == STATUS_LINK_STATE {
        let link = r64(indication + status::STATUS_BUFFER as u64);
        let n = ndis();
        let up = link != 0 && r32(link + ndis_link_state::MEDIA_CONNECT_STATE as u64) == CONNECTED;
        if up != n.link {
            n.link = up;
            say(if up { "the card has its link" } else { "the card lost its link" });
        }
    }
}

extern "win64" fn oid_request_complete(_handle: u64, _request: u64, status: i32) {
    ndis().oid_status = Some(status);
}

extern "win64" fn indicate_receive_net_buffer_lists(_handle: u64, lists: u64, _port: u32, _count: u32, flags: u32) {
    // NDIS_RECEIVE_FLAGS_RESOURCES: the driver takes the lists back when this returns.
    let resources = flags & 0x2 != 0;
    let n = ndis();
    if resources {
        // Copied now: they are not the driver's to wait for.
        if let Some(b) = n.bridge.as_mut() {
            b.received(lists, false);
        }
    } else {
        n.indicated.push((lists, true));
    }
}

extern "win64" fn send_net_buffer_lists_complete(_handle: u64, lists: u64, _flags: u32) {
    ndis().completed.push(lists);
}

extern "win64" fn remove_miniport(_handle: u64) -> i32 {
    fail("the driver asks NDIS to remove it (NdisMRemoveMiniport): its card failed");
}

/// What the driver has not been given: each stops ndiskpi, saying which. Only a protocol bound to
/// NetKVM's own would reach them, and nothing binds to it.
mod not_given {
    use super::fail;
    macro_rules! stubs {
        ($($f:ident => $name:literal,)*) => {
            $(pub extern "win64" fn $f() -> i32 {
                fail(concat!("the driver called ", $name, ", which ndiskpi does not give"))
            })*
        };
    }
    stubs! {
        open_adapter_ex => "NdisOpenAdapterEx",
        close_adapter_ex => "NdisCloseAdapterEx",
        oid_request => "NdisOidRequest",
        send_net_buffer_lists => "NdisSendNetBufferLists",
        return_net_buffer_lists => "NdisReturnNetBufferLists",
        get_device_property => "NdisMGetDeviceProperty",
        allocate_clone_net_buffer_list => "NdisAllocateCloneNetBufferList",
        free_clone_net_buffer_list => "NdisFreeCloneNetBufferList",
        register_io_port_range => "NdisMRegisterIoPortRange",
    }
}

table! { pub fn table {
    "NdisMRegisterMiniportDriver" => register_miniport_driver,
    "NdisMDeregisterMiniportDriver" => nothing_to_undo,
    "NdisSetOptionalHandlers" => set_optional_handlers,
    "NdisGetVersion" => get_version,
    "NdisRegisterDeviceEx" => register_device_ex,
    "NdisDeregisterDeviceEx" => nothing_to_undo,
    "NdisGetDeviceReservedExtension" => get_device_reserved_extension,
    "NdisRegisterProtocolDriver" => register_protocol_driver,
    "NdisDeregisterProtocolDriver" => nothing_to_undo,
    "NdisOpenConfigurationEx" => open_configuration_ex,
    "NdisOpenConfigurationKeyByName" => open_configuration_key_by_name,
    "NdisReadConfiguration" => read_configuration,
    "NdisCloseConfiguration" => close_configuration,
    "NdisReadNetworkAddress" => read_network_address,
    "NdisMGetBusData" => get_bus_data,
    "NdisMMapIoSpace" => map_io_space,
    "NdisMUnmapIoSpace" => unmap_io_space,
    "NdisMRegisterInterruptEx" => register_interrupt_ex,
    "NdisMDeregisterInterruptEx" => nothing_to_undo,
    "NdisMSynchronizeWithInterruptEx" => synchronize_with_interrupt_ex,
    "NdisMQueueDpcEx" => queue_dpc_ex,
    "NdisMRegisterScatterGatherDma" => register_scatter_gather_dma,
    "NdisMDeregisterScatterGatherDma" => nothing_to_undo,
    "NdisMAllocateSharedMemory" => allocate_shared_memory,
    "NdisMFreeSharedMemory" => free_shared_memory,
    "NdisMAllocateNetBufferSGList" => allocate_net_buffer_sg_list,
    "NdisMFreeNetBufferSGList" => free_net_buffer_sg_list,
    "NdisAllocateNetBufferListPool" => allocate_net_buffer_list_pool,
    "NdisFreeNetBufferListPool" => free_net_buffer_list_pool,
    "NdisAllocateNetBufferAndNetBufferList" => allocate_net_buffer_and_net_buffer_list,
    "NdisFreeNetBufferList" => free_net_buffer_list,
    "NdisMSetMiniportAttributes" => set_miniport_attributes,
    "NdisMIndicateStatusEx" => indicate_status_ex,
    "NdisMOidRequestComplete" => oid_request_complete,
    "NdisMIndicateReceiveNetBufferLists" => indicate_receive_net_buffer_lists,
    "NdisMSendNetBufferListsComplete" => send_net_buffer_lists_complete,
    "NdisMRemoveMiniport" => remove_miniport,
    "NdisMDeregisterIoPortRange" => nothing_to_undo,
    "NdisAllocateMemoryWithTagPriority" => util::ndis_allocate_memory_with_tag_priority,
    "NdisFreeMemoryWithTagPriority" => util::ndis_free_memory_with_tag_priority,
    "NdisFreeMemory" => util::ndis_free_memory,
    "NdisInitializeEvent" => util::ndis_initialize_event,
    "NdisSetEvent" => util::ndis_set_event,
    "NdisResetEvent" => util::ndis_reset_event,
    "NdisWaitEvent" => util::ndis_wait_event,
    "NdisMSleep" => util::ndis_m_sleep,
    "NdisAllocateRWLock" => util::ndis_allocate_rw_lock,
    "NdisFreeRWLock" => util::ndis_free_rw_lock,
    "NdisAcquireRWLockRead" => util::ndis_acquire_rw_lock_read,
    "NdisAcquireRWLockWrite" => util::ndis_acquire_rw_lock_write,
    "NdisReleaseRWLock" => util::ndis_release_rw_lock,
    "NdisAllocateIoWorkItem" => util::ndis_allocate_io_work_item,
    "NdisFreeIoWorkItem" => util::ndis_free_io_work_item,
    "NdisQueueIoWorkItem" => util::ndis_queue_io_work_item,
    "NdisAllocateMdl" => util::ndis_allocate_mdl,
    "NdisFreeMdl" => util::ndis_free_mdl,
    "NdisInitializeString" => util::ndis_initialize_string,
    "NdisGroupActiveProcessorCount" => util::ndis_group_active_processor_count,
    "NdisProcessorNumberToIndex" => util::ndis_processor_number_to_index,
    "NdisWriteErrorLogEntry" => util::ndis_write_error_log_entry,
    "NdisOpenAdapterEx" => not_given::open_adapter_ex,
    "NdisCloseAdapterEx" => not_given::close_adapter_ex,
    "NdisOidRequest" => not_given::oid_request,
    "NdisSendNetBufferLists" => not_given::send_net_buffer_lists,
    "NdisReturnNetBufferLists" => not_given::return_net_buffer_lists,
    "NdisMGetDeviceProperty" => not_given::get_device_property,
    "NdisAllocateCloneNetBufferList" => not_given::allocate_clone_net_buffer_list,
    "NdisFreeCloneNetBufferList" => not_given::free_clone_net_buffer_list,
    "NdisMRegisterIoPortRange" => not_given::register_io_port_range,
} }

// ---- Starting the card.

/// The resources of the card, as NDIS gives them to MiniportInitializeEx: its memory BARs and a
/// line interrupt.
fn resources() -> u64 {
    let bars = &state().bars;
    let count = bars.len() as u64 + 1;
    let list = world::allocate(cml::PARTIAL_DESCRIPTORS as u64 + count * cmd::SIZE as u64, 16);
    w16(list + cml::VERSION as u64, 1);
    w16(list + cml::REVISION as u64, 1);
    w32(list + cml::COUNT as u64, count as u32);
    for (i, &(_, base, _, size)) in bars.iter().enumerate() {
        let d = list + cml::PARTIAL_DESCRIPTORS as u64 + i as u64 * cmd::SIZE as u64;
        w8(d + cmd::TYPE as u64, RESOURCE_MEMORY);
        w8(d + cmd::SHARE_DISPOSITION as u64, 1); // CmResourceShareDeviceExclusive
        halves(d + cmd::U_MEMORY_START as u64, base);
        w32(d + cmd::U_MEMORY_LENGTH as u64, size as u32);
    }
    let d = list + cml::PARTIAL_DESCRIPTORS as u64 + bars.len() as u64 * cmd::SIZE as u64;
    w8(d + cmd::TYPE as u64, RESOURCE_INTERRUPT);
    w8(d + cmd::SHARE_DISPOSITION as u64, 3); // CmResourceShareShared
    w16(d + cmd::FLAGS as u64, 0); // level-sensitive: a line, not messages
    w32(d + cmd::U_INTERRUPT_LEVEL as u64, 11);
    w32(d + cmd::U_INTERRUPT_VECTOR as u64, 11);
    halves(d + cmd::U_INTERRUPT_AFFINITY as u64, 1);
    list
}

/// A 64-bit value at a place aligned to 4 only (the descriptors are packed to 4 bytes).
fn halves(at: u64, v: u64) {
    w32(at, v as u32);
    w32(at + 4, (v >> 32) as u32);
}

/// An object's header: type, revision, size.
fn header(at: u64, kind: u8, revision: u8, size: u16) {
    w8(at + oh::TYPE as u64, kind);
    w8(at + oh::REVISION as u64, revision);
    w16(at + oh::SIZE_FIELD as u64, size);
}

/// The card, from MiniportInitializeEx on, and the loop: never returns.
pub fn start_the_card(number: u32, fail_after: u64, rogue: bool) -> ! {
    map_bars();
    say(&format!(
        "its card: {}",
        state()
            .bars
            .iter()
            .map(|&(bar, base, _, size)| format!("BAR{bar} at {base:#x} ({size} bytes)"))
            .collect::<Vec<_>>()
            .join(", ")
    ));
    let n = ndis();
    n.adapter_handle = handle("the adapter's handle");
    update_time();
    let parameters = world::allocate(init::SIZE as u64, 16);
    header(parameters, TYPE_INIT_PARAMETERS, 1, init::SIZE as u16);
    w64(parameters + init::ALLOCATED_RESOURCES as u64, resources());
    let initialize: extern "win64" fn(u64, u64, u64) -> i32 =
        unsafe { core::mem::transmute(handler(mdc::INITIALIZE_HANDLER_EX)) };
    let r = initialize(n.adapter_handle, 0, parameters);
    after_a_call();
    say(&format!("MiniportInitializeEx gave {r:#x}"));
    if r != NDIS_STATUS_SUCCESS {
        fail("the driver did not start on its card");
    }
    if rogue {
        super::trespass("ROGUE"); // W3
    }
    // Restart: from now on it sends and indicates.
    // What the driver told NDIS during the call (its context, its card): read again.
    let n = ndis();
    let restart = world::allocate(ndis_miniport_restart_parameters::SIZE as u64, 16);
    header(restart, TYPE_RESTART_PARAMETERS, 1, ndis_miniport_restart_parameters::SIZE as u16);
    let f: extern "win64" fn(u64, u64) -> i32 = unsafe { core::mem::transmute(handler(mdc::RESTART_HANDLER)) };
    let r = f(n.context, restart);
    after_a_call();
    say(&format!("MiniportRestart gave {r:#x}"));
    // The packet filter: what a protocol's binding sets first.
    let filter = world::allocate(4, 16);
    w32(filter, FILTER);
    let r = set_oid(OID_GEN_CURRENT_PACKET_FILTER, filter, 4);
    say(&format!("the packet filter set to {FILTER:#x}: {r:#x}"));
    let n = ndis();
    n.started = true;
    n.bridge = Some(Bridge::start(n.mac, number, fail_after, n.source));
    n.bridge.as_ref().unwrap().link(n.link);
    say(&format!("ready, MAC {}, start {number}", mac(&n.mac)));
    let mut look = 0;
    let mut message = [0u8; 64];
    loop {
        // The kernel's FAIL_AFTER (R1 of N15): counted from the frames handed so far.
        let got = helix_user::try_receive(CONTROL, &mut message);
        if got.len >= 0
            && let Some(count) = protocol::read_fail_after(&message[..got.len as usize])
            && count > 0
            && let Some(b) = ndis().bridge.as_mut()
        {
            b.fail_after = b.handed + count as u64;
        }
        let busy = pass();
        if helix_user::time() >= look {
            let n = ndis();
            if let Some(b) = n.bridge.as_ref() {
                b.link(n.link);
            }
            look = helix_user::time() + 1907;
        }
        if !busy {
            helix_user::sleep_until(helix_user::time() + 1);
        }
    }
}

/// An OID set, as a protocol would send it: its status (waiting for it, if the driver pends it).
fn set_oid(code: u32, buffer: u64, length: u32) -> i32 {
    let n = ndis();
    let request = world::allocate(oid::SIZE as u64, 16);
    header(request, TYPE_OID_REQUEST, 1, (oid::RESERVED2 + 2) as u16);
    w32(request + oid::REQUEST_TYPE as u64, REQUEST_SET);
    w32(request + oid::DATA_SET_INFORMATION_OID as u64, code);
    w64(request + oid::DATA_SET_INFORMATION_INFORMATION_BUFFER as u64, buffer);
    w32(request + oid::DATA_SET_INFORMATION_INFORMATION_BUFFER_LENGTH as u64, length);
    n.oid_status = None;
    let f: extern "win64" fn(u64, u64) -> i32 = unsafe { core::mem::transmute(handler(mdc::OID_REQUEST_HANDLER)) };
    let r = f(n.context, request);
    after_a_call();
    if r != NDIS_STATUS_PENDING {
        return r;
    }
    for _ in 0..20_000 {
        if let Some(status) = ndis().oid_status {
            return status;
        }
        pass();
        helix_user::sleep_until(helix_user::time() + 1);
    }
    NDIS_STATUS_FAILURE
}

/// The time on the page Windows shares with drivers (KSYSTEM_TIME: High2Time, then LowPart, then
/// High1Time, as Windows writes it).
fn update_time() {
    let now = UNIX_EPOCH + helix_user::time() * 524_288 / 100;
    let at = SHARED_DATA + SYSTEM_TIME;
    w32(at + 8, (now >> 32) as u32);
    w32(at, now as u32);
    w32(at + 4, (now >> 32) as u32);
}

/// What the driver indicated and completed during a call into it, dealt with now.
fn after_a_call() {
    let n = ndis();
    let indicated = core::mem::take(&mut n.indicated);
    let completed = core::mem::take(&mut n.completed);
    if let Some(b) = n.bridge.as_mut() {
        for (lists, give_back) in indicated {
            if n.frames_in < 3 {
                let one = r64(lists + nbl::FIRST_NET_BUFFER as u64);
                say(&format!(
                    "frame {} from the card: EtherType {:#06x}, {} bytes",
                    n.frames_in + 1,
                    bridge::ether_type(one),
                    r32(one + nb::DATA_LENGTH as u64)
                ));
            }
            n.frames_in += 1;
            b.received(lists, give_back);
        }
        for lists in completed {
            b.sent(lists);
        }
    } else {
        // Before the bridge (init): lists given back as they come, ndiskpi's sends are none.
        for (lists, give_back) in indicated {
            if give_back {
                return_lists(lists);
            }
        }
    }
}

fn return_lists(lists: u64) {
    let f: extern "win64" fn(u64, u64, u32) =
        unsafe { core::mem::transmute(handler(mdc::RETURN_NET_BUFFER_LISTS_HANDLER)) };
    f(ndis().context, lists, 0);
}

/// One pass around the driver: whether anything was done.
pub fn pass() -> bool {
    let n = ndis();
    if n.passing || n.isr == 0 {
        // Inside a pass already (a wait in the driver), or before its interrupt: the DPCs and work
        // items only.
        let dpcs = super::ntos::run_dpcs();
        return dpcs | util::run_works();
    }
    n.passing = true;
    update_time();
    let mut busy = false;
    // The interrupt, as if it came: the ISR reads (and clears) the card's status, and its DPC
    // runs whether or not it claimed one (the DPC looks at the queues itself).
    let isr: extern "win64" fn(u64, u64, u64) -> u8 = unsafe { core::mem::transmute(n.isr) };
    let out = n.throttle + 16; // QueueDefaultInterruptDpc, and TargetProcessors after it
    busy |= isr(n.interrupt_context, out, out + 8) != 0;
    let mut contexts: VecDeque<u64> = VecDeque::from([0]);
    contexts.extend(ndis().dpcs.drain(..));
    let mut rounds = 0;
    while let Some(context) = contexts.pop_front() {
        let n = ndis();
        w32(n.throttle, 1000); // MaxNblsToIndicate
        w8(n.throttle + 4, 0); // MoreNblsPending
        let dpc: extern "win64" fn(u64, u64, u64, u64) = unsafe { core::mem::transmute(n.dpc) };
        dpc(n.interrupt_context, context, n.throttle, 0);
        after_a_call();
        let n = ndis();
        busy |= r8(n.throttle + 4) != 0;
        contexts.extend(n.dpcs.drain(..));
        rounds += 1;
        if rounds > 64 {
            break; // the rest on the next pass
        }
    }
    busy |= super::ntos::run_dpcs();
    busy |= util::run_works();
    after_a_call();
    // The lists the driver indicated go back to it, now that its indication returned.
    let n = ndis();
    let back = n.bridge.as_mut().map(|b| b.to_give_back()).unwrap_or_default();
    for lists in back {
        return_lists(lists);
        busy = true;
    }
    after_a_call();
    // What `net` sends, each a list of one to the driver.
    let n = ndis();
    if n.started && n.link {
        let context = n.context;
        let send: extern "win64" fn(u64, u64, u32, u32) =
            unsafe { core::mem::transmute(handler(mdc::SEND_NET_BUFFER_LISTS_HANDLER)) };
        let mut sends = Vec::new();
        if let Some(b) = n.bridge.as_mut() {
            busy |= b.pass(&mut |list| sends.push(list));
        }
        for list in sends {
            send(context, list, 0, 0);
            after_a_call();
        }
    }
    ndis().passing = false;
    busy
}

/// The card's first BAR, as mapped (where ROGUE reads after it).
pub fn first_bar() -> Option<(u64, u64)> {
    state().bars.first().map(|&(_, _, va, size)| (va, size))
}
