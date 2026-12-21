use desktop_pilot::frame::{Frame, Region};

const TABLE: Region = Region {
    x: 10,
    y: 4,
    width: 20,
    height: 10,
};
fn screen(points: &[(usize, usize)]) -> Frame {
    let mut pixels = vec![0; 100 * 80 * 4];
    for &(x, y) in points {
        pixels[(y * 100 + x) * 4] = 255;
    }
    Frame::sized(pixels, 100, 80).unwrap()
}

#[test]
fn guard_always_protects_button_and_context() {
    let blank = screen(&[]);
    let noise = screen(&[(31, 30)]);
    assert!(!blank.allows_click(&noise, 80, 60, None).unwrap());
    assert!(blank.allows_click(&noise, 80, 60, Some(TABLE)).unwrap());
    for point in [(80, 60), (96, 76), (64, 44), (10, 4), (29, 13)] {
        assert!(
            !blank
                .allows_click(&screen(&[point]), 80, 60, Some(TABLE))
                .unwrap()
        );
    }
    assert!(
        !blank
            .allows_click(&blank.crop(TABLE).unwrap(), 0, 0, Some(TABLE))
            .unwrap()
    );
}

#[test]
fn thresholds_count_pixels_inside_half_open_bounds() {
    let blank = screen(&[]);
    let other = screen(&[(10, 4), (29, 13), (30, 4), (10, 14)]);
    assert!(TABLE.differs(&blank, &other, 2).unwrap());
    assert!(!TABLE.differs(&blank, &other, 3).unwrap());
    assert!(TABLE.differs(&blank, &other, 0).is_err());
    assert!(TABLE.differs(&blank, &other, 201).is_err());
    let crop = other.crop(TABLE).unwrap();
    assert_eq!((crop.width, crop.height), (20, 10));
    assert!(
        crop.bounds()
            .differs(&crop, &blank.crop(TABLE).unwrap(), 2)
            .unwrap()
    );
}

#[test]
fn invalid_rectangles_fail_closed() {
    let frame = screen(&[]);
    for bad in [
        Region {
            x: u32::MAX,
            ..TABLE
        },
        Region { width: 0, ..TABLE },
        Region {
            height: u32::MAX,
            ..TABLE
        },
        Region { y: 71, ..TABLE },
    ] {
        assert!(frame.crop(bad).is_err());
        assert!(frame.allows_click(&frame, 0, 0, Some(bad)).is_err());
    }
}

#[test]
fn nearest_neighbor_preserves_pixels_and_bounds() {
    let img = screen(&[(0, 0), (1, 1)]);
    assert_eq!(img.enlarged(1).unwrap().png(), img.png());
    let scaled = img.enlarged(3).unwrap();
    let area = Region {
        x: 0,
        y: 0,
        width: 3,
        height: 3,
    };
    assert!(
        area.differs(&scaled, &screen(&[]).enlarged(3).unwrap(), 9)
            .unwrap()
    );
    assert!(img.enlarged(5).is_err());
    assert!(img.enlarged(0).is_err());
}
