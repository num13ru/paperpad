use super::*;
use crate::{
    application_input::ApplicationInput,
    application_renderer::ApplicationRenderer,
    application_ui::ApplicationUi,
    deck::{Deck, Target},
};
use paper_protocol::{
    Mono1Frame, V2Pointer,
    V2PointerPhase::{Down, Up},
};
use std::sync::Arc;
const VIEW: (u16, u16) = (1272, 1624);
fn panel() -> Panel {
    Panel {
        track: Some(("first".into(), 1)),
        title: "First Light".into(),
        artist: "PaperSpoon Demo".into(),
        album: "Morning".into(),
        playing: true,
        shuffle: Some(false),
        repeat: Some(RepeatMode::Off),
        elapsed: Some(12),
        remaining: Some(168),
        progress: Some(4369),
        ..Panel::default()
    }
}
fn fixture(source: &str) -> (Arc<Deck>, ApplicationUi, ApplicationInput) {
    let deck = Arc::new(Deck::parse(source).unwrap());
    deck.player(panel());
    let mut ui = ApplicationUi::new(deck.clone());
    let mut input = ApplicationInput::default();
    input.set_viewport(&mut ui, Some(VIEW));
    (deck, ui, input)
}
fn grid(n: u8, w: u8, h: u8) -> String {
    format!(
        "version=1\ngrid={{columns={n},rows={n}}}\nkeys=[{{kind='widget',id='now_playing',slot=1,col_span={w},row_span={h}}}]"
    )
}
fn diff(a: &Mono1Frame, b: &Mono1Frame, allowed: &[Rect]) {
    let mut d = (0, VIEW.0, VIEW.1, 0, 0);
    for y in 0..VIEW.1 {
        for x in 0..VIEW.0 {
            if a.pixel(x, y) != b.pixel(x, y) {
                assert!(allowed.iter().any(|r| r.contains(x, y)), "spill {x},{y}");
                d = (d.0 + 1, d.1.min(x), d.2.min(y), d.3.max(x), d.4.max(y));
            }
        }
    }
    assert!(d.0 > 0);
    let bytes = paper_protocol::encode_v2_frame(1, b).unwrap().len();
    eprintln!("changed {d:?} bytes={bytes}");
}
fn render(renderer: &mut ApplicationRenderer, ui: &ApplicationUi) -> Mono1Frame {
    renderer.render(ui, VIEW.0, VIEW.1).unwrap()
}
fn export(name: &str, frame: &Mono1Frame) {
    export_area(
        name,
        frame,
        Rect {
            x: 0,
            y: 0,
            width: frame.width(),
            height: frame.height(),
        },
    );
}
fn export_area(name: &str, frame: &Mono1Frame, area: Rect) {
    if let Some(dir) = std::env::var_os("PAPERSPOON_TEST_FRAMES") {
        let pixels = image::GrayImage::from_fn(area.width.into(), area.height.into(), |x, y| {
            image::Luma([
                if frame.pixel(area.x + x as u16, area.y + y as u16)
                    == Some(paper_protocol::Mono1Pixel::Black)
                {
                    0
                } else {
                    255
                },
            ])
        });
        pixels
            .save(std::path::Path::new(&dir).join(format!("{name}.png")))
            .unwrap();
    }
}

#[test]
fn matrix_and_cover_activation() {
    use crate::now_playing_provider::{FakeMusic, MediaProvider};
    let load = FakeMusic::default().artwork_loader();
    let image = image::DynamicImage::ImageLuma8(
        load("first", &std::sync::atomic::AtomicBool::new(false))
            .unwrap()
            .unwrap(),
    );
    let mut renderer = ApplicationRenderer::new().unwrap();
    for (n, w, h, width, height, lines, buttons, timed) in [
        (4, 1, 1, 278, 278, 0, 0, false),
        (4, 1, 2, 278, 596, 2, 0, false),
        (4, 2, 1, 596, 278, 2, 1, false),
        (8, 4, 2, 596, 278, 2, 1, false),
        (6, 4, 2, 808, 384, 2, 1, true),
        (4, 4, 2, 1232, 596, 3, 3, true),
        (4, 2, 4, 596, 1232, 3, 5, true),
        (4, 4, 3, 1232, 914, 3, 5, true),
    ] {
        let (deck, mut ui, mut input) = fixture(&grid(n, w, h));
        let bounds = ui.layout(1272, 1624).unwrap().buttons[0].bounds;
        assert_eq!((bounds.width, bounds.height), (width, height));
        let mut data = panel();
        let size = PlayerLayout::new(bounds, &data).cover.width;
        for artwork in [false, true] {
            if artwork {
                data.art.push(Arc::new(Panel::prepare_cover(&image, size)));
                deck.player(data.clone());
                ui = ui.latest();
            }
            let p = PlayerLayout::new(bounds, &data);
            assert_eq!(
                (p.lines.len(), p.buttons.len(), p.seek.is_some()),
                (lines, buttons, timed)
            );
            if let Some((title, _, _)) = p.lines.first() {
                if width >= height {
                    assert_eq!(title.x, p.cover.x + p.cover.width + 32);
                } else {
                    assert_eq!(title.y, p.cover.y + p.cover.height + 32);
                }
            }
            let original = render(&mut renderer, &ui);
            for &(area, _, text) in &p.lines {
                assert!(
                    (area.x..area.x + 8).any(|x| (area.y..area.y + area.height).any(|y| {
                        original.pixel(x, y) == Some(paper_protocol::Mono1Pixel::Black)
                    })),
                    "expected {text:?} near the left edge of {area:?}"
                );
            }
            export(&format!("{n}-{w}x{h}-{artwork}"), &original);
            if artwork {
                export_area(&format!("widget-{n}-{w}x{h}"), &original, bounds);
            }
            let area = p.cover_hit;
            if lines == 0 {
                assert_eq!(area, bounds);
            }
            let down = V2Pointer::new(Down, area.x, area.y);
            let up = V2Pointer::new(Up, area.x + area.width - 1, area.y + area.height - 1);
            let result = input.handle_pointer(&mut ui, down);
            assert!(!result.visual_changed && result.activation.is_none());
            assert_eq!(original, render(&mut renderer, &ui));
            let result = input.handle_pointer(&mut ui, up);
            assert!(!result.visual_changed);
            assert_eq!(
                result.activation.unwrap().intent.media.unwrap().control,
                Control::OpenMusic
            );
            assert!(input.handle_pointer(&mut ui, up).activation.is_none());
            assert_eq!(original, render(&mut renderer, &ui));
            input.handle_pointer(&mut ui, down);
            assert!(
                input
                    .handle_pointer(&mut ui, V2Pointer::new(Up, 0, 0))
                    .activation
                    .is_none()
            );
            for (r, _, _) in p.lines {
                for phase in [Down, Up] {
                    let result = input.handle_pointer(&mut ui, V2Pointer::new(phase, r.x, r.y));
                    assert!(!result.visual_changed && result.activation.is_none());
                }
            }
        }
    }
}

#[test]
fn workspace_regression() {
    let deck =
        Arc::new(Deck::parse(include_str!("../../../examples/deck-workspace.toml")).unwrap());
    deck.navigate(0, Some("music"));
    deck.player(Panel {
        track: Some(("song".into(), 1)),
        progress: Some(0),
        ..Default::default()
    });
    let mut ui = ApplicationUi::new(deck);
    let mut input = ApplicationInput::default();
    input.set_viewport(&mut ui, Some(VIEW));
    let mut renderer = ApplicationRenderer::new().unwrap();
    let original = render(&mut renderer, &ui);
    let p = ui.layout(1272, 1624).unwrap().buttons[0]
        .player
        .clone()
        .unwrap();
    let play = p
        .buttons
        .iter()
        .find(|b| matches!(b.1, Control::PlayPause(_)))
        .unwrap()
        .0;
    for r in [play, p.seek.unwrap()] {
        input.handle_pointer(&mut ui, V2Pointer::new(Down, r.x, r.y));
        diff(&original, &render(&mut renderer, &ui), &[r]);
        input.handle_pointer(&mut ui, V2Pointer::new(Up, r.x, r.y));
        assert_eq!(original, render(&mut renderer, &ui));
    }
}

#[test]
fn unknown_duration_and_reload_during_hold() {
    let source = grid(4, 4, 3);
    let (deck, mut ui, mut input) = fixture(&source);
    let mut data = panel();
    let bounds = ui.layout(1272, 1624).unwrap().buttons[0].bounds;
    let p = PlayerLayout::new(bounds, &data);
    let bar = p.seek.unwrap();
    let cover = p.cover;
    let modes = p.buttons[0].0;
    input.handle_pointer(&mut ui, V2Pointer::new(Down, bar.x, bar.y));
    data.progress = None;
    data.elapsed = None;
    data.remaining = None;
    data.shuffle = None;
    data.title = "A long title 界 ".repeat(100);
    data.artist.clear();
    deck.player(data.clone());
    ui = ui.latest();
    let p = PlayerLayout::new(bounds, &data);
    assert_eq!(p.seek, Some(bar));
    assert_eq!(p.cover, cover);
    assert!(p.hit(bar.x, bar.y, false).is_none());
    assert!(p.hit(modes.x, modes.y, false).is_none());
    assert!(
        input
            .handle_pointer(&mut ui, V2Pointer::new(Up, bar.x, bar.y))
            .activation
            .is_none()
    );
    let mut renderer = ApplicationRenderer::new().unwrap();
    export("unknown", &render(&mut renderer, &ui));
    for (w, h) in [(1, 1), (165, 241), (1271, 1623)] {
        renderer.render(&ui, w, h).unwrap();
    }
    input.handle_pointer(&mut ui, V2Pointer::new(Down, cover.x, cover.y));
    // Keep the pointer inside both covers but change the widget's span.
    deck.install(
        Deck::parse(&grid(4, 4, 2)).unwrap(),
        &mut Default::default(),
    );
    ui = ui.latest();
    assert!(
        input
            .handle_pointer(&mut ui, V2Pointer::new(Up, cover.x, cover.y))
            .activation
            .is_none()
    );
}

#[test]
fn feedback_and_confirmations_are_local() {
    let (deck, mut ui, mut input) = fixture(&grid(4, 4, 3));
    let data = panel();
    let bounds = ui.layout(1272, 1624).unwrap().buttons[0].bounds;
    let p = PlayerLayout::new(bounds, &data);
    let mut renderer = ApplicationRenderer::new().unwrap();
    let original = render(&mut renderer, &ui);
    for (area, control, label) in
        p.buttons
            .iter()
            .copied()
            .chain([(p.seek.unwrap(), Control::Seek(0), "Seek")])
    {
        eprintln!("{label}");
        let down = V2Pointer::new(Down, area.x, area.y);
        assert!(input.handle_pointer(&mut ui, down).activation.is_none());
        let pressed = render(&mut renderer, &ui);
        diff(&original, &pressed, &[area]);
        export(label, &pressed);
        let release = input.handle_pointer(&mut ui, V2Pointer::new(Up, area.x, area.y));
        assert_eq!(
            release.activation.unwrap().intent.media.unwrap().control,
            control
        );
        assert_eq!(original, render(&mut renderer, &ui));
        input.handle_pointer(&mut ui, down);
        assert!(
            input
                .handle_pointer(&mut ui, V2Pointer::new(Up, p.cover.x, p.cover.y))
                .activation
                .is_none()
        );
        assert_eq!(original, render(&mut renderer, &ui));
        let mut changed = data.clone();
        let mut allowed = vec![area];
        match control {
            Control::PlayPause(_) => changed.playing = false,
            Control::Repeat(_) => changed.repeat = Some(RepeatMode::All),
            Control::Shuffle(_) => changed.shuffle = Some(true),
            Control::Seek(_) => {
                changed.elapsed = Some(13);
                changed.remaining = Some(167);
                changed.progress = Some(4733);
                allowed.push(p.times.unwrap());
            }
            _ => continue,
        }
        deck.player(changed);
        diff(&original, &render(&mut renderer, &ui.latest()), &allowed);
        if matches!(control, Control::Seek(_)) {
            let mut sought = data.clone();
            sought.progress = Some(65535);
            sought.elapsed = Some(180);
            sought.remaining = Some(0);
            deck.player(sought);
            diff(&original, &render(&mut renderer, &ui.latest()), &allowed);
        }
        deck.player(data.clone());
    }
    let seek = p.seek.unwrap();
    input.handle_pointer(&mut ui, V2Pointer::new(Down, seek.x, seek.y));
    let pressed = render(&mut renderer, &ui);
    let side = u32::from(p.cover.width);
    let mut art = data.clone();
    art.art.push(Arc::new(image::GrayImage::new(side, side)));
    deck.player(art);
    ui = ui.latest();
    diff(&pressed, &render(&mut renderer, &ui), &[p.cover]);
    let release =
        input.handle_pointer(&mut ui, V2Pointer::new(Up, seek.x + seek.width - 1, seek.y));
    assert_eq!(
        release.activation.unwrap().intent.media.unwrap().control,
        Control::Seek(65535)
    );
}

#[test]
fn navigation_and_track_replacement() {
    let (deck, mut ui, mut input) =
        fixture(include_str!("../../../examples/deck-now-playing.toml"));
    for (id, name) in [(9, "music"), (14, "small"), (2, "wide")] {
        let area = ui
            .layout(1272, 1624)
            .unwrap()
            .buttons
            .into_iter()
            .find(|b| b.id == id)
            .unwrap()
            .bounds;
        input.handle_pointer(&mut ui, V2Pointer::new(Down, area.x, area.y));
        let action = input
            .handle_pointer(&mut ui, V2Pointer::new(Up, area.x, area.y))
            .activation
            .unwrap();
        assert_eq!(action.intent.target, Target::Page(name.into()));
        assert!(deck.navigate(action.intent.revision, Some(name)));
        ui = ui.latest();
    }
    input.handle_pointer(&mut ui, V2Pointer::new(Down, 60, 90));
    deck.player(Panel::default());
    ui = ui.latest();
    let tap = input
        .handle_pointer(&mut ui, V2Pointer::new(Up, 60, 90))
        .activation
        .unwrap()
        .intent
        .media
        .unwrap();
    assert_eq!(
        tap,
        MediaTap {
            control: Control::OpenMusic,
            track: None
        }
    );
}

#[test]
fn contact_is_scoped_to_the_presentation_and_capability() {
    let (deck, mut ui, mut input) = fixture(&grid(4, 4, 3));
    let data = panel();
    let bounds = ui.layout(1272, 1624).unwrap().buttons[0].bounds;
    let p = PlayerLayout::new(bounds, &data);
    let cover = p.cover;
    let seek = p.seek.unwrap();
    for r in [cover, seek] {
        let down = V2Pointer::new(Down, r.x, r.y);
        let up = V2Pointer::new(Up, r.x, r.y);
        input.handle_pointer(&mut ui, down);
        input.set_viewport(&mut ui, None);
        input.set_viewport(&mut ui, Some(VIEW));
        assert!(input.handle_pointer(&mut ui, up).activation.is_none());
        input.handle_pointer(&mut ui, down);
        input.handle_pointer(&mut ui, down);
        assert!(input.handle_pointer(&mut ui, up).activation.is_none());
    }
    input.handle_pointer(&mut ui, V2Pointer::new(Down, cover.x, cover.y));
    assert!(
        input
            .handle_pointer(&mut ui, V2Pointer::new(Up, seek.x, seek.y))
            .activation
            .is_none()
    );
    input.handle_pointer(&mut ui, V2Pointer::new(Down, seek.x, seek.y));
    let mut next = data.clone();
    next.track = Some(("first".into(), 3));
    deck.player(next);
    ui = ui.latest();
    assert!(
        input
            .handle_pointer(&mut ui, V2Pointer::new(Up, seek.x, seek.y))
            .activation
            .is_none()
    );
}

#[test]
fn same_geometry_has_the_same_local_layout() {
    let (_, a, _) = fixture(&grid(4, 2, 1));
    let (_, b, _) = fixture(&grid(8, 4, 2));
    assert_eq!(
        a.layout(1272, 1624).unwrap().buttons[0].player,
        b.layout(1272, 1624).unwrap().buttons[0].player
    );
}

#[test]
fn two_players_share_state_but_not_feedback() {
    let (deck, mut ui, mut input) = fixture(
        "version=1\ngrid={columns=4,rows=4}\nkeys=[{kind='widget',id='now_playing',slot=2,col_span=2},{kind='widget',id='now_playing',slot=10,col_span=2}]",
    );
    let mut renderer = ApplicationRenderer::new().unwrap();
    assert_eq!(ui.player_sizes(VIEW), (vec![246], false));
    assert_eq!(ui.hit(1272, 1624, 60, 90), None);
    let original = render(&mut renderer, &ui);
    let controls = ui
        .layout(1272, 1624)
        .unwrap()
        .buttons
        .into_iter()
        .map(|b| b.player.unwrap().buttons[0].0)
        .collect::<Vec<_>>();
    let r = controls[1];
    input.handle_pointer(&mut ui, V2Pointer::new(Down, r.x, r.y));
    diff(&original, &render(&mut renderer, &ui), &[r]);
    let mut changed = panel();
    changed.playing = false;
    deck.player(changed);
    ui = ui.latest();
    assert!(
        input
            .handle_pointer(&mut ui, V2Pointer::new(Up, r.x, r.y))
            .activation
            .is_none()
    );
    diff(&original, &render(&mut renderer, &ui), &controls);
}

#[test]
fn sweep_fit_boundaries() {
    let mut data = panel();
    data.title = "界".repeat(300);
    for w in 1..=1280 {
        for h in 1..=1280 {
            let bounds = Rect {
                x: 27,
                y: 51,
                width: w,
                height: h,
            };
            let p = PlayerLayout::new(bounds, &data);
            let mut areas = vec![p.cover_hit];
            areas.extend(p.buttons.iter().map(|b| b.0));
            areas.extend(p.seek);
            areas.extend(p.times);
            areas.extend(p.lines.iter().map(|l| l.0));
            for (i, &r) in areas.iter().enumerate() {
                assert!(
                    r.width > 0
                        && r.height > 0
                        && bounds.contains(r.x, r.y)
                        && bounds.contains(r.x + r.width - 1, r.y + r.height - 1),
                    "{bounds:?} {r:?}"
                );
                for other in areas.iter().take(i) {
                    assert!(
                        r.x >= other.x + other.width
                            || other.x >= r.x + r.width
                            || r.y >= other.y + other.height
                            || other.y >= r.y + r.height,
                        "{bounds:?} {r:?} {other:?}"
                    );
                }
            }
        }
    }
}
