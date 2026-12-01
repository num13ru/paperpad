use super::*;

fn pw6_decoder() -> TypeBDecoder {
    TypeBDecoder::new(
        TouchGeometry::new(
            AxisRange::new(0, 1271).unwrap(),
            AxisRange::new(0, 1695).unwrap(),
            1272,
            1696,
        )
        .unwrap(),
    )
}

fn pointer_input(kind: PointerEventKind, x: i16, y: i16) -> Option<DecodedInput> {
    Some(DecodedInput::Pointer(PointerEvent {
        kind,
        detail: PRIMARY_BUTTON_DETAIL,
        point: PhysicalPoint { x, y },
    }))
}

fn begin_contact(decoder: &mut TypeBDecoder, tracking_id: i32, x: i32, y: i32) {
    assert_eq!(decoder.feed(EV_ABS, ABS_MT_TRACKING_ID, tracking_id), None);
    assert_eq!(decoder.feed(EV_ABS, ABS_MT_POSITION_X, x), None);
    assert_eq!(decoder.feed(EV_ABS, ABS_MT_POSITION_Y, y), None);
}

#[test]
fn observed_pw6_sequence_emits_identity_mapped_primary_pair() {
    let mut decoder = pw6_decoder();
    begin_contact(&mut decoder, 0, 636, 848);
    assert_eq!(
        decoder.feed(EV_SYN, SYN_REPORT, 0),
        pointer_input(PointerEventKind::Press, 636, 848)
    );
    assert_eq!(decoder.feed(EV_ABS, ABS_MT_TRACKING_ID, -1), None);
    assert_eq!(
        decoder.feed(EV_SYN, SYN_REPORT, 0),
        pointer_input(PointerEventKind::Release, 636, 848)
    );
}

#[test]
fn release_uses_latest_coordinates_from_final_report() {
    let mut decoder = pw6_decoder();
    begin_contact(&mut decoder, 1, 100, 200);
    assert_eq!(
        decoder.feed(EV_SYN, SYN_REPORT, 0),
        pointer_input(PointerEventKind::Press, 100, 200)
    );
    assert_eq!(decoder.feed(EV_ABS, ABS_MT_POSITION_X, 1200), None);
    assert_eq!(decoder.feed(EV_ABS, ABS_MT_POSITION_Y, 1600), None);
    assert_eq!(decoder.feed(EV_ABS, ABS_MT_TRACKING_ID, -1), None);
    assert_eq!(
        decoder.feed(EV_SYN, SYN_REPORT, 0),
        pointer_input(PointerEventKind::Release, 1200, 1600)
    );
}

#[test]
fn incomplete_reports_defer_press_and_never_emit_orphan_release() {
    let mut decoder = pw6_decoder();
    assert_eq!(decoder.feed(EV_ABS, ABS_MT_TRACKING_ID, 7), None);
    assert_eq!(decoder.feed(EV_ABS, ABS_MT_POSITION_X, 100), None);
    assert_eq!(decoder.feed(EV_SYN, SYN_REPORT, 0), None);
    assert_eq!(decoder.feed(EV_ABS, ABS_MT_POSITION_Y, 200), None);
    assert_eq!(
        decoder.feed(EV_SYN, SYN_REPORT, 0),
        pointer_input(PointerEventKind::Press, 100, 200)
    );
    assert_eq!(decoder.disconnect(), Some(DecodedInput::CancelContact));
    assert_eq!(decoder.disconnect(), None);

    assert_eq!(decoder.feed(EV_ABS, ABS_MT_TRACKING_ID, 8), None);
    assert_eq!(decoder.feed(EV_ABS, ABS_MT_TRACKING_ID, -1), None);
    assert_eq!(decoder.feed(EV_SYN, SYN_REPORT, 0), None);
}

#[test]
fn secondary_slot_is_ignored_and_never_promoted() {
    let mut decoder = pw6_decoder();
    assert_eq!(decoder.feed(EV_ABS, ABS_MT_SLOT, 1), None);
    begin_contact(&mut decoder, 10, 300, 400);
    assert_eq!(decoder.feed(EV_SYN, SYN_REPORT, 0), None);

    assert_eq!(decoder.feed(EV_ABS, ABS_MT_SLOT, 0), None);
    begin_contact(&mut decoder, 11, 500, 600);
    assert_eq!(
        decoder.feed(EV_SYN, SYN_REPORT, 0),
        pointer_input(PointerEventKind::Press, 500, 600)
    );

    assert_eq!(decoder.feed(EV_ABS, ABS_MT_SLOT, 1), None);
    assert_eq!(decoder.feed(EV_ABS, ABS_MT_TRACKING_ID, -1), None);
    assert_eq!(decoder.feed(EV_SYN, SYN_REPORT, 0), None);
    assert_eq!(decoder.disconnect(), Some(DecodedInput::CancelContact));
}

#[test]
fn syn_dropped_cancels_once_discards_report_and_recovers() {
    let mut decoder = pw6_decoder();
    begin_contact(&mut decoder, 20, 700, 800);
    assert!(matches!(
        decoder.feed(EV_SYN, SYN_REPORT, 0),
        Some(DecodedInput::Pointer(_))
    ));
    assert_eq!(
        decoder.feed(EV_SYN, SYN_DROPPED, 0),
        Some(DecodedInput::CancelContact)
    );
    assert_eq!(decoder.feed(EV_ABS, ABS_MT_TRACKING_ID, 21), None);
    assert_eq!(decoder.feed(EV_ABS, ABS_MT_POSITION_X, 900), None);
    assert_eq!(decoder.feed(EV_ABS, ABS_MT_POSITION_Y, 1000), None);
    assert_eq!(decoder.feed(EV_SYN, SYN_REPORT, 0), None);

    begin_contact(&mut decoder, 22, 901, 1001);
    assert_eq!(
        decoder.feed(EV_SYN, SYN_REPORT, 0),
        pointer_input(PointerEventKind::Press, 901, 1001)
    );
}

#[test]
fn replacement_tracking_id_cancels_before_new_press() {
    let mut decoder = pw6_decoder();
    begin_contact(&mut decoder, 30, 10, 20);
    assert!(matches!(
        decoder.feed(EV_SYN, SYN_REPORT, 0),
        Some(DecodedInput::Pointer(_))
    ));
    assert_eq!(
        decoder.feed(EV_ABS, ABS_MT_TRACKING_ID, 31),
        Some(DecodedInput::CancelContact)
    );
    assert_eq!(decoder.feed(EV_ABS, ABS_MT_POSITION_X, 11), None);
    assert_eq!(decoder.feed(EV_ABS, ABS_MT_POSITION_Y, 21), None);
    assert_eq!(
        decoder.feed(EV_SYN, SYN_REPORT, 0),
        pointer_input(PointerEventKind::Press, 11, 21)
    );
}

#[test]
fn malformed_primary_state_cancels_and_waits_for_report_boundary() {
    let mut decoder = pw6_decoder();
    begin_contact(&mut decoder, 40, 100, 100);
    assert!(matches!(
        decoder.feed(EV_SYN, SYN_REPORT, 0),
        Some(DecodedInput::Pointer(_))
    ));
    assert_eq!(
        decoder.feed(EV_ABS, ABS_MT_TRACKING_ID, -2),
        Some(DecodedInput::CancelContact)
    );
    assert_eq!(decoder.feed(EV_ABS, ABS_MT_TRACKING_ID, 41), None);
    assert_eq!(decoder.feed(EV_SYN, SYN_REPORT, 0), None);
    assert_eq!(decoder.feed(EV_ABS, ABS_MT_SLOT, -1), None);
    assert_eq!(decoder.feed(EV_SYN, SYN_REPORT, 0), None);
}

#[test]
fn coordinates_scale_round_and_clamp_to_physical_extent() {
    let geometry = TouchGeometry::new(
        AxisRange::new(100, 1100).unwrap(),
        AxisRange::new(-100, 900).unwrap(),
        101,
        201,
    )
    .unwrap();
    let mut decoder = TypeBDecoder::new(geometry);
    begin_contact(&mut decoder, 50, 600, 400);
    assert_eq!(
        decoder.feed(EV_SYN, SYN_REPORT, 0),
        pointer_input(PointerEventKind::Press, 50, 100)
    );
    assert_eq!(decoder.disconnect(), Some(DecodedInput::CancelContact));

    begin_contact(&mut decoder, 51, 2000, -200);
    assert_eq!(
        decoder.feed(EV_SYN, SYN_REPORT, 0),
        pointer_input(PointerEventKind::Press, 100, 0)
    );
}

#[test]
fn invalid_axis_ranges_and_extents_are_rejected() {
    assert!(AxisRange::new(1, 1).is_err());
    let valid = AxisRange::new(0, 1).unwrap();
    assert!(TouchGeometry::new(valid, valid, 0, 1).is_err());
    assert!(TouchGeometry::new(valid, valid, 1, 0).is_err());
    assert!(TouchGeometry::new(valid, valid, 32_769, 1).is_err());
}

#[test]
fn event_record_reads_require_complete_fixed_size_records() {
    assert_eq!(complete_record_count(48, 16).unwrap(), 3);
    assert_eq!(
        complete_record_count(47, 16).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        complete_record_count(0, 0).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
}
