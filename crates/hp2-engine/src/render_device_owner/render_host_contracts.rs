use super::*;

#[test]
fn rgba7_expands_only_initialized_clamped_texels() {
    // The last row ends at its third pixel; the first row's padding is
    // deliberately different from its right edge.
    let source = [
        1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 99, 99, 99, 99, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24,
    ];
    let mut out = Vec::new();
    unsafe { expand_clamped_rgba7(&mut out, source.as_ptr(), 4, 3, 3, 2) };
    assert_eq!(
        out,
        [
            1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23,
            24, 21, 22, 23, 24, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 21, 22, 23, 24,
        ]
    );
    let capacity = out.capacity();
    unsafe { expand_clamped_rgba7(&mut out, source.as_ptr(), 4, 3, 3, 2) };
    assert_eq!(out.capacity(), capacity);
}

#[cfg(feature = "compiled-script-catalog")]
#[test]
fn surface_texture_bias_preserves_native_fused_dot_rounding() {
    let owner = crate::render_owner::render_test_support::owner("surface-axis-rounding");
    let access = owner.access();
    let device = crate::render_owner::render_test_support::construct(access, "WgpuDrv.WgpuRenderDevice");
    {
        let host = policy(access, device.cast(), ptr::null_mut(), 1, 1).unwrap();
        let vector = |bits: [u32; 3]| hp2_abi::FVector {
            x: f32::from_bits(bits[0]),
            y: f32::from_bits(bits[1]),
            z: f32::from_bits(bits[2]),
        };
        let mut facet: FSurfaceFacet = unsafe { std::mem::zeroed() };
        // Actual matching native/Core facet: separate arithmetic rounds the
        // Y bias one ULP below FVector::operator|, shifting sampled UVs.
        facet.map_coords.origin = vector([0xc30b0655, 0xc392d733, 0x441015f7]);
        facet.map_coords.x_axis = vector([0xbf5db3d0, 0xbf000000, 0x374a98c8]);
        facet.map_coords.y_axis = vector([0x3efffff8, 0xbf5db3da, 0xb33bbd28]);
        host.call.borrow_mut().facet = ptr::addr_of_mut!(facet);
        host.surface_axes().unwrap();
        let call = host.call.borrow();
        assert_eq!(call.x_axis[3].to_bits(), 0x43859f8c);
        assert_eq!(call.y_axis[3].to_bits(), 0x4338d2b7);
    }
    owner.shutdown().unwrap();
}
