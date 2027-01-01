//! Cursor and absolute coordinates on the encoded picture.
use super::*;
#[test]
fn the_cursor_maps_onto_the_stream_bars_included() {
    // A 1920x1080 display right of the primary one.
    let rect = Rect {
        left: 2560,
        top: 0,
        right: 4480,
        bottom: 1080,
    };
    let at = |x, y, picture| rect.cursor([x, y], picture);
    assert_eq!(at(2560, 0, None), Some((0., 0.)));
    assert_eq!(at(2560 + 960, 540, None), Some((0.5, 0.5)));
    // Off the display, its right and bottom edges included.
    for (x, y) in [(2559, 10), (4480, 10), (3000, -1), (3000, 1080), (100, 100)] {
        assert_eq!(at(x, y, None), None, "{x},{y}");
    }
    // The display letterboxed into a 4:3 stream: its 16:9 picture in
    // 1600x1200 sits at (0, 150).
    let stream = (1600, 1200);
    let picture = butterpollo_media_policy::display_policy::picture((1920, 1080), stream).unwrap();
    assert_eq!(picture, (0, 150, 1600, 900));
    assert_eq!(
        at(2560, 0, Some((stream, picture))),
        Some((0., 150. / 1200.))
    );
    assert_eq!(
        at(2560 + 960, 540, Some((stream, picture))),
        Some((0.5, 0.5))
    );
    // The stream point maps back onto the same display point, as absolute
    // input does.
    let (x, y) = at(2560 + 480, 270, Some((stream, picture))).unwrap();
    let back = butterpollo_media_policy::display_policy::stream_to_picture(
        (f64::from(x), f64::from(y)),
        stream,
        picture,
    );
    assert!(
        (back.0 - 0.25).abs() < 1e-6 && (back.1 - 0.25).abs() < 1e-6,
        "{back:?}"
    );
    // A degenerate rectangle is no display.
    let empty = Rect {
        right: 2560,
        ..rect
    };
    assert_eq!(empty.cursor([2560, 0], None), None);
}

#[test]
fn a_capped_stream_maps_absolute_input_onto_the_whole_display() {
    let at = |stream: (u32, u32)| {
        let mut injector = recording();
        injector.0.rect = Some(Rect {
            left: 0,
            top: 0,
            right: 3840,
            bottom: 2160,
        });
        injector.0.stream = Some(stream);
        injector
            .apply(&Event::Absolute {
                x: 50,
                y: 50,
                width: 100,
                height: 100,
            })
            .unwrap();
        calls().into_iter().flatten().collect::<Vec<_>>()
    };
    // A 4K display coded at 1440p keeps its shape, so the picture fills the
    // coded frame: the same stream point is the same display point as at native
    // 4K, never a point of the 2560x1440 frame taken as the display itself.
    assert_eq!(at((2560, 1440)), at((3840, 2160)));
    assert_eq!(at((2560, 1440)).len(), 1, "one absolute move");
}

#[test]
fn a_turned_portrait_display_maps_the_stream_upright() {
    // A 2560x1440 monitor turned to portrait left of the primary one: Windows
    // gives its desktop the turned size, and capture streams it upright.
    let rect = Rect {
        left: -1440,
        top: 0,
        right: 0,
        bottom: 2560,
    };
    let at = |x, y, picture| rect.cursor([x, y], picture);
    assert_eq!(at(-1440, 0, None), Some((0., 0.)));
    assert_eq!(at(-720, 1280, None), Some((0.5, 0.5)));
    assert_eq!(at(-1440, 1920, None), Some((0., 0.75)));
    // Its old landscape extent is off the display now.
    assert_eq!(at(-1440, 2560, None), None);
    assert_eq!(at(1000, 100, None), None);
    // A portrait phone's 1080x2400 stream holds the 9:16 desktop with bars
    // above and below, and a point maps there and back.
    let stream = (1080, 2400);
    let picture = butterpollo_media_policy::display_policy::picture((1440, 2560), stream).unwrap();
    assert_eq!(picture, (0, 240, 1080, 1920));
    assert_eq!(at(-1440, 0, Some((stream, picture))), Some((0., 0.1)));
    let (x, y) = at(-1440 + 360, 1920, Some((stream, picture))).unwrap();
    let back = butterpollo_media_policy::display_policy::stream_to_picture(
        (f64::from(x), f64::from(y)),
        stream,
        picture,
    );
    assert!(
        (back.0 - 0.25).abs() < 1e-6 && (back.1 - 0.75).abs() < 1e-6,
        "{back:?}"
    );
}

#[test]
fn classic_fullscreen_pointer_maps_between_the_pillars() {
    for (width, height) in [(800, 600), (1024, 768), (1440, 1080)] {
        let display = Rect {
            left: -width,
            top: 0,
            right: 0,
            bottom: height,
        };
        let picture = display.picture(Some((1920, 1080)));
        assert_eq!(picture, Some(((1920, 1080), (240, 0, 1440, 1080))));
        assert_eq!(display.cursor([-width, 0], picture), Some((0.125, 0.)));
        for (x, expected) in [
            (0, -width),
            (240, -width),
            (960, -width / 2),
            (1680, -1),
            (1920, -1),
        ] {
            let map = super::super::coordinates::Mapping {
                display,
                screen: display,
                picture,
            };
            assert_eq!(map.absolute(x, 540, 1920, 1080).0, [expected, height / 2]);
        }
    }
}

#[test]
fn a_size_of_any_shape_takes_every_pointer_where_the_player_sees_it() {
    // The player's own sizes: 5:4, 21:9, an upright one, a wide one on an upright phone, and
    // one larger than the stream, which another program can still set.
    for (size, stream) in [
        ((1280, 1024), (1920, 1080)),
        ((640, 480), (3440, 1440)),
        ((1720, 720), (1920, 1080)),
        ((720, 1280), (1920, 1080)),
        ((1280, 720), (1080, 2400)),
        ((2560, 1920), (1920, 1080)),
    ] {
        let display = Rect {
            left: 100,
            top: -50,
            right: 100 + size.0,
            bottom: -50 + size.1,
        };
        let picture = display.picture(Some(stream));
        let (_, (x, y, width, height)) = picture.expect("bars around another shape");
        // It keeps its shape within the even sizes video needs, in the middle.
        let shape = f64::from(size.0) / f64::from(size.1);
        let shown = f64::from(width) / f64::from(height);
        assert!((shape / shown - 1.).abs() < 0.005, "{size:?} in {stream:?}");
        assert!(x == 0 || y == 0);
        assert!(
            (stream.0 - width).abs_diff(2 * x) <= 2 && (stream.1 - height).abs_diff(2 * y) <= 2
        );
        for (across, down) in [(0., 0.), (0.25, 0.75), (0.5, 0.5), (1., 1.)] {
            let seen = (
                f64::from(x) + across * f64::from(width),
                f64::from(y) + down * f64::from(height),
            );
            let wanted = [
                100. + across * f64::from(size.0 - 1),
                -50. + down * f64::from(size.1 - 1),
            ];
            let mapping = super::super::coordinates::Mapping {
                display,
                screen: display,
                picture,
            };
            // The mouse, in whole pixels of the stream.
            let (pixel, _) = mapping.absolute(
                seen.0.round() as i16,
                seen.1.round() as i16,
                stream.0 as i16,
                stream.1 as i16,
            );
            let step = (f64::from(size.0) / f64::from(width)).max(1.) + 0.5;
            for (at, want) in pixel.into_iter().zip(wanted) {
                assert!(
                    (f64::from(at) - want).abs() <= step,
                    "{size:?}: {at} {want}"
                );
            }
            // Touch and pen, in fractions of the stream.
            let touch = super::super::coordinates::on_display(
                (seen.0 / f64::from(stream.0)) as f32,
                (seen.1 / f64::from(stream.1)) as f32,
                picture,
            );
            assert!(
                (f64::from(touch.0) - across).abs() < 1e-4,
                "{size:?}: {touch:?}"
            );
            assert!(
                (f64::from(touch.1) - down).abs() < 1e-4,
                "{size:?}: {touch:?}"
            );
        }
        // A finger on a bar ends at the picture's edge.
        assert_eq!(
            super::super::coordinates::on_display(0., 0., picture),
            (0., 0.)
        );
    }
}
