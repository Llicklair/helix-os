//! What a driver asks of NDIS.SYS (69 of NetKVM's 100 imports): NDIS 6 as a miniport sees it, for
//! one adapter, one thread and no interrupts. ndiskpi is the NDIS that loads the driver, starts it
//! on its card, and passes frames between it and `net`.

use super::world::fail;

/// What the driver has not been given yet: each stops ndiskpi, saying which.
mod not_yet {
    use super::fail;
    macro_rules! stubs {
        ($($f:ident => $name:literal,)*) => {
            $(pub extern "win64" fn $f() -> i32 {
                fail(concat!("the driver called ", $name, ", which ndiskpi does not do yet"))
            })*
        };
    }
    stubs! {
    ndis_free_rw_lock => "NdisFreeRWLock",
    ndis_free_io_work_item => "NdisFreeIoWorkItem",
    ndis_queue_io_work_item => "NdisQueueIoWorkItem",
    ndis_allocate_io_work_item => "NdisAllocateIoWorkItem",
    ndis_m_oid_request_complete => "NdisMOidRequestComplete",
    ndis_m_deregister_scatter_gather_dma => "NdisMDeregisterScatterGatherDma",
    ndis_m_register_scatter_gather_dma => "NdisMRegisterScatterGatherDma",
    ndis_m_synchronize_with_interrupt_ex => "NdisMSynchronizeWithInterruptEx",
    ndis_m_deregister_interrupt_ex => "NdisMDeregisterInterruptEx",
    ndis_m_register_interrupt_ex => "NdisMRegisterInterruptEx",
    ndis_free_net_buffer_list_pool => "NdisFreeNetBufferListPool",
    ndis_allocate_net_buffer_list_pool => "NdisAllocateNetBufferListPool",
    ndis_m_deregister_miniport_driver => "NdisMDeregisterMiniportDriver",
    ndis_acquire_rw_lock_write => "NdisAcquireRWLockWrite",
    ndis_m_indicate_status_ex => "NdisMIndicateStatusEx",
    ndis_m_set_miniport_attributes => "NdisMSetMiniportAttributes",
    ndis_set_optional_handlers => "NdisSetOptionalHandlers",
    ndis_open_configuration_ex => "NdisOpenConfigurationEx",
    ndis_get_version => "NdisGetVersion",
    ndis_write_error_log_entry => "NdisWriteErrorLogEntry",
    ndis_open_configuration_key_by_name => "NdisOpenConfigurationKeyByName",
    ndis_release_rw_lock => "NdisReleaseRWLock",
    ndis_acquire_rw_lock_read => "NdisAcquireRWLockRead",
    ndis_free_clone_net_buffer_list => "NdisFreeCloneNetBufferList",
    ndis_allocate_clone_net_buffer_list => "NdisAllocateCloneNetBufferList",
    ndis_allocate_net_buffer_and_net_buffer_list => "NdisAllocateNetBufferAndNetBufferList",
    ndis_m_get_bus_data => "NdisMGetBusData",
    ndis_m_unmap_io_space => "NdisMUnmapIoSpace",
    ndis_m_register_miniport_driver => "NdisMRegisterMiniportDriver",
    ndis_register_protocol_driver => "NdisRegisterProtocolDriver",
    ndis_read_configuration => "NdisReadConfiguration",
    ndis_close_configuration => "NdisCloseConfiguration",
    ndis_read_network_address => "NdisReadNetworkAddress",
    ndis_free_memory => "NdisFreeMemory",
    ndis_initialize_event => "NdisInitializeEvent",
    ndis_set_event => "NdisSetEvent",
    ndis_reset_event => "NdisResetEvent",
    ndis_wait_event => "NdisWaitEvent",
    ndis_initialize_string => "NdisInitializeString",
    ndis_allocate_memory_with_tag_priority => "NdisAllocateMemoryWithTagPriority",
    ndis_free_memory_with_tag_priority => "NdisFreeMemoryWithTagPriority",
    ndis_free_net_buffer_list => "NdisFreeNetBufferList",
    ndis_m_queue_dpc_ex => "NdisMQueueDpcEx",
    ndis_m_sleep => "NdisMSleep",
    ndis_m_indicate_receive_net_buffer_lists => "NdisMIndicateReceiveNetBufferLists",
    ndis_register_device_ex => "NdisRegisterDeviceEx",
    ndis_deregister_device_ex => "NdisDeregisterDeviceEx",
    ndis_get_device_reserved_extension => "NdisGetDeviceReservedExtension",
    ndis_deregister_protocol_driver => "NdisDeregisterProtocolDriver",
    ndis_m_map_io_space => "NdisMMapIoSpace",
    ndis_send_net_buffer_lists => "NdisSendNetBufferLists",
    ndis_return_net_buffer_lists => "NdisReturnNetBufferLists",
    ndis_oid_request => "NdisOidRequest",
    ndis_open_adapter_ex => "NdisOpenAdapterEx",
    ndis_close_adapter_ex => "NdisCloseAdapterEx",
    ndis_m_get_device_property => "NdisMGetDeviceProperty",
    ndis_m_send_net_buffer_lists_complete => "NdisMSendNetBufferListsComplete",
    ndis_allocate_mdl => "NdisAllocateMdl",
    ndis_free_mdl => "NdisFreeMdl",
    ndis_m_allocate_net_buffer_sg_list => "NdisMAllocateNetBufferSGList",
    ndis_m_free_net_buffer_sg_list => "NdisMFreeNetBufferSGList",
    ndis_allocate_rw_lock => "NdisAllocateRWLock",
    ndis_group_active_processor_count => "NdisGroupActiveProcessorCount",
    ndis_m_allocate_shared_memory => "NdisMAllocateSharedMemory",
    ndis_m_free_shared_memory => "NdisMFreeSharedMemory",
    ndis_m_remove_miniport => "NdisMRemoveMiniport",
    ndis_m_register_io_port_range => "NdisMRegisterIoPortRange",
    ndis_m_deregister_io_port_range => "NdisMDeregisterIoPortRange",
    ndis_processor_number_to_index => "NdisProcessorNumberToIndex",
    }
}

table! { pub fn table {
    "NdisFreeRWLock" => not_yet::ndis_free_rw_lock,
    "NdisFreeIoWorkItem" => not_yet::ndis_free_io_work_item,
    "NdisQueueIoWorkItem" => not_yet::ndis_queue_io_work_item,
    "NdisAllocateIoWorkItem" => not_yet::ndis_allocate_io_work_item,
    "NdisMOidRequestComplete" => not_yet::ndis_m_oid_request_complete,
    "NdisMDeregisterScatterGatherDma" => not_yet::ndis_m_deregister_scatter_gather_dma,
    "NdisMRegisterScatterGatherDma" => not_yet::ndis_m_register_scatter_gather_dma,
    "NdisMSynchronizeWithInterruptEx" => not_yet::ndis_m_synchronize_with_interrupt_ex,
    "NdisMDeregisterInterruptEx" => not_yet::ndis_m_deregister_interrupt_ex,
    "NdisMRegisterInterruptEx" => not_yet::ndis_m_register_interrupt_ex,
    "NdisFreeNetBufferListPool" => not_yet::ndis_free_net_buffer_list_pool,
    "NdisAllocateNetBufferListPool" => not_yet::ndis_allocate_net_buffer_list_pool,
    "NdisMDeregisterMiniportDriver" => not_yet::ndis_m_deregister_miniport_driver,
    "NdisAcquireRWLockWrite" => not_yet::ndis_acquire_rw_lock_write,
    "NdisMIndicateStatusEx" => not_yet::ndis_m_indicate_status_ex,
    "NdisMSetMiniportAttributes" => not_yet::ndis_m_set_miniport_attributes,
    "NdisSetOptionalHandlers" => not_yet::ndis_set_optional_handlers,
    "NdisOpenConfigurationEx" => not_yet::ndis_open_configuration_ex,
    "NdisGetVersion" => not_yet::ndis_get_version,
    "NdisWriteErrorLogEntry" => not_yet::ndis_write_error_log_entry,
    "NdisOpenConfigurationKeyByName" => not_yet::ndis_open_configuration_key_by_name,
    "NdisReleaseRWLock" => not_yet::ndis_release_rw_lock,
    "NdisAcquireRWLockRead" => not_yet::ndis_acquire_rw_lock_read,
    "NdisFreeCloneNetBufferList" => not_yet::ndis_free_clone_net_buffer_list,
    "NdisAllocateCloneNetBufferList" => not_yet::ndis_allocate_clone_net_buffer_list,
    "NdisAllocateNetBufferAndNetBufferList" => not_yet::ndis_allocate_net_buffer_and_net_buffer_list,
    "NdisMGetBusData" => not_yet::ndis_m_get_bus_data,
    "NdisMUnmapIoSpace" => not_yet::ndis_m_unmap_io_space,
    "NdisMRegisterMiniportDriver" => not_yet::ndis_m_register_miniport_driver,
    "NdisRegisterProtocolDriver" => not_yet::ndis_register_protocol_driver,
    "NdisReadConfiguration" => not_yet::ndis_read_configuration,
    "NdisCloseConfiguration" => not_yet::ndis_close_configuration,
    "NdisReadNetworkAddress" => not_yet::ndis_read_network_address,
    "NdisFreeMemory" => not_yet::ndis_free_memory,
    "NdisInitializeEvent" => not_yet::ndis_initialize_event,
    "NdisSetEvent" => not_yet::ndis_set_event,
    "NdisResetEvent" => not_yet::ndis_reset_event,
    "NdisWaitEvent" => not_yet::ndis_wait_event,
    "NdisInitializeString" => not_yet::ndis_initialize_string,
    "NdisAllocateMemoryWithTagPriority" => not_yet::ndis_allocate_memory_with_tag_priority,
    "NdisFreeMemoryWithTagPriority" => not_yet::ndis_free_memory_with_tag_priority,
    "NdisFreeNetBufferList" => not_yet::ndis_free_net_buffer_list,
    "NdisMQueueDpcEx" => not_yet::ndis_m_queue_dpc_ex,
    "NdisMSleep" => not_yet::ndis_m_sleep,
    "NdisMIndicateReceiveNetBufferLists" => not_yet::ndis_m_indicate_receive_net_buffer_lists,
    "NdisRegisterDeviceEx" => not_yet::ndis_register_device_ex,
    "NdisDeregisterDeviceEx" => not_yet::ndis_deregister_device_ex,
    "NdisGetDeviceReservedExtension" => not_yet::ndis_get_device_reserved_extension,
    "NdisDeregisterProtocolDriver" => not_yet::ndis_deregister_protocol_driver,
    "NdisMMapIoSpace" => not_yet::ndis_m_map_io_space,
    "NdisSendNetBufferLists" => not_yet::ndis_send_net_buffer_lists,
    "NdisReturnNetBufferLists" => not_yet::ndis_return_net_buffer_lists,
    "NdisOidRequest" => not_yet::ndis_oid_request,
    "NdisOpenAdapterEx" => not_yet::ndis_open_adapter_ex,
    "NdisCloseAdapterEx" => not_yet::ndis_close_adapter_ex,
    "NdisMGetDeviceProperty" => not_yet::ndis_m_get_device_property,
    "NdisMSendNetBufferListsComplete" => not_yet::ndis_m_send_net_buffer_lists_complete,
    "NdisAllocateMdl" => not_yet::ndis_allocate_mdl,
    "NdisFreeMdl" => not_yet::ndis_free_mdl,
    "NdisMAllocateNetBufferSGList" => not_yet::ndis_m_allocate_net_buffer_sg_list,
    "NdisMFreeNetBufferSGList" => not_yet::ndis_m_free_net_buffer_sg_list,
    "NdisAllocateRWLock" => not_yet::ndis_allocate_rw_lock,
    "NdisGroupActiveProcessorCount" => not_yet::ndis_group_active_processor_count,
    "NdisMAllocateSharedMemory" => not_yet::ndis_m_allocate_shared_memory,
    "NdisMFreeSharedMemory" => not_yet::ndis_m_free_shared_memory,
    "NdisMRemoveMiniport" => not_yet::ndis_m_remove_miniport,
    "NdisMRegisterIoPortRange" => not_yet::ndis_m_register_io_port_range,
    "NdisMDeregisterIoPortRange" => not_yet::ndis_m_deregister_io_port_range,
    "NdisProcessorNumberToIndex" => not_yet::ndis_processor_number_to_index,
} }

/// The driver's DriverEntry, with its DRIVER_OBJECT and registry path: what it gives back.
pub fn driver_entry(entry: extern "win64" fn(u64, u64) -> i32) -> i32 {
    let _ = entry;
    fail("ndiskpi does not call DriverEntry yet")
}

/// The card, from MiniportInitializeEx on, and the loop: never returns.
pub fn start_the_card(_number: u32, _fail_after: u64, _rogue: bool) -> ! {
    fail("ndiskpi does not start the card yet")
}

/// One pass around the driver: whether anything was done.
pub fn pass() -> bool {
    super::ntos::run_dpcs()
}
