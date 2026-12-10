//! The layouts against the driver itself: an NDIS 6 driver writes, in the header of each
//! structure it gives NDIS, its type, its revision and its size, the size through the last member
//! of that revision. NetKVM's code has these (netkvm.sys of virtio-win 0.1.302, w10/amd64: the
//! constants of its `mov` instructions with an NDIS object type in their low byte).
use crate::layout::*;

#[test]
fn the_sizes_netkvm_writes() {
    // Type 0x8a, revision 2: through CancelDirectOidRequestHandler.
    assert_eq!(ndis_miniport_driver_characteristics::CANCEL_DIRECT_OID_REQUEST_HANDLER + 8, 152);
    // 0x96 (an OID request), 1: through Reserved2.
    assert_eq!(ndis_oid_request::RESERVED2 + 2, 236);
    // 0x84, 1: through MessageInfoTable.
    assert_eq!(ndis_miniport_interrupt_characteristics::MESSAGE_INFO_TABLE + 8, 96);
    // 0x83, 1: through ScatterGatherListSize.
    assert_eq!(ndis_sg_dma_description::SCATTER_GATHER_LIST_SIZE + 4, 36);
    // 0x98, 1: the whole of it.
    assert_eq!(ndis_status_indication::SIZE, 112);
    // 0x95, 2: through DirectOidRequestCompleteHandler.
    assert_eq!(ndis_protocol_driver_characteristics::DIRECT_OID_REQUEST_COMPLETE_HANDLER + 8, 128);
    // 0x9e, 1: through InterfaceType.
    assert_eq!(ndis_miniport_adapter_registration_attributes::INTERFACE_TYPE + 4, 28);
    // 0x9f, 2: through PowerManagementCapabilitiesEx.
    assert_eq!(ndis_miniport_adapter_general_attributes::POWER_MANAGEMENT_CAPABILITIES_EX + 8, 224);
    // 0x85, 1: through DeviceClassGuid.
    assert_eq!(ndis_device_object_attributes::DEVICE_CLASS_GUID + 8, 56);
    // 0xa9, 1: through Flags (its padding after it is not counted).
    assert_eq!(ndis_configuration_object::FLAGS + 4, 20);
}
