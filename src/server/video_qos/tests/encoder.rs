use super::*;

#[test]
fn the_encoder_is_configured_for_the_rate_the_viewer_asked_for() {
    for fps in [60, 90, 120] {
        let qos = super::smoke::session(fps, Quality::Balanced);
        assert_eq!(qos.encoder_fps(), fps);
    }
}

#[test]
fn a_viewer_that_asked_for_nothing_keeps_the_default_rate() {
    let mut qos = VideoQoS::default();
    qos.advance_ms(2000);
    qos.users.insert(1, UserData::default());
    assert_eq!(qos.encoder_fps(), FPS);
}

#[test]
fn asking_for_less_than_the_default_does_not_change_what_the_encoder_gets() {
    // Encoders have always been built for 30 fps. A viewer on a slow link asks for fewer
    // frames, which shortens the capture interval, and the encoded stream says 30.
    for fps in [MIN_FPS, 10, 24] {
        let qos = super::smoke::session(fps, Quality::Balanced);
        assert_eq!(qos.encoder_fps(), FPS);
    }
}

#[test]
fn the_slowest_viewer_sets_the_rate() {
    let mut qos = super::smoke::session(120, Quality::Balanced);
    qos.users.insert(
        2,
        UserData {
            custom_fps: Some(30),
            quality: Some((0, Quality::Balanced)),
            ..Default::default()
        },
    );
    assert_eq!(qos.encoder_fps(), 30);
}

#[test]
fn the_rate_never_leaves_the_supported_range() {
    let mut qos = super::smoke::session(MAX_FPS, Quality::Balanced);
    assert_eq!(qos.encoder_fps(), MAX_FPS);
    for _ in 0..3 {
        qos.user_network_delay(1, 4000);
    }
    let fps = qos.encoder_fps();
    assert!(fps >= FPS && fps <= MAX_FPS);
}

#[test]
fn a_software_encoder_is_capped_once_the_frame_size_passes_what_it_sustains() {
    // Measured: the per-frame cost steps from ~18 ms to ~55 ms between 4.09 and
    // 4.51 megapixels, so only sizes past that step lose the higher rates.
    assert_eq!(software_fps_cap(3840, 2160), Some(FPS));
    assert_eq!(software_fps_cap(2688, 1680), Some(FPS));
    // Below the step the encoder outruns what a viewer asks for, and capping it
    // would slow down sessions that run at the viewer's rate today.
    assert_eq!(software_fps_cap(2560, 1600), None);
    assert_eq!(software_fps_cap(2560, 1440), None);
    assert_eq!(software_fps_cap(1920, 1080), None);
}

#[test]
fn a_viewer_asking_for_more_frames_than_the_encoder_manages_gets_the_encoders_rate() {
    let mut qos = super::smoke::session(120, Quality::Balanced);
    qos.new_display("display".to_owned());
    qos.set_display_fps_cap("display", Some(26));
    assert_eq!(qos.encoder_fps(), FPS);
    let mut qos = super::smoke::session(120, Quality::Balanced);
    qos.new_display("display".to_owned());
    qos.set_display_fps_cap("display", Some(90));
    assert_eq!(qos.encoder_fps(), 90);
}

#[test]
fn a_hardware_encoder_leaves_the_viewers_rate_alone() {
    let mut qos = super::smoke::session(120, Quality::Balanced);
    qos.new_display("display".to_owned());
    assert_eq!(qos.encoder_fps(), MAX_FPS);
}

#[test]
fn the_capture_interval_follows_a_software_encoders_sustainable_rate() {
    let mut qos = super::smoke::session(120, Quality::Balanced);
    qos.new_display("display".to_owned());
    qos.set_display_fps_cap("display", Some(26));
    for _ in 0..30 {
        qos.user_network_delay(1, 10);
        qos.update_display_data("display", 1);
    }
    assert_eq!(qos.fps(), 26);
    assert_eq!(qos.spf().as_millis(), 38);
}
