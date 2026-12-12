//! The screen history: what counts as a change, what is stored for it, and
//! what leaves when a limit is reached. Made pictures, no screen.

use pcbridge_core::frame::{FrameError, FrameSpec, PixelFormat};
use pcbridge_core::recording::{
    Encoded, Encoder, FrameComparer, FrameTime, GLOW_STEP, History, HistoryLimits, MAX_BOXES,
    PixelBox, RecordingError, StoredPicture, TILE,
};

const SECOND: i64 = 1_000_000_000;

/// A producer's buffer: padded rows, an offset, and four bytes a pixel.
#[derive(Clone)]
struct Screen {
    width: u32,
    height: u32,
    format: PixelFormat,
    padding: u32,
    offset: u32,
    bytes: Vec<u8>,
}

impl Screen {
    fn new(width: u32, height: u32) -> Self {
        Self::with(width, height, PixelFormat::Bgrx, 12, 32)
    }

    fn with(width: u32, height: u32, format: PixelFormat, padding: u32, offset: u32) -> Self {
        let stride = (width * 4 + padding) as usize;
        Self {
            width,
            height,
            format,
            padding,
            offset,
            // 0xEE everywhere, padding included: a byte read from the wrong
            // place does not go unnoticed.
            bytes: vec![0xEE; offset as usize + stride * height as usize],
        }
    }

    fn spec(&self) -> FrameSpec {
        let stride = self.width * 4 + self.padding;
        FrameSpec {
            format: self.format,
            width: self.width,
            height: self.height,
            stride,
            offset: self.offset,
            size: stride * self.height,
        }
    }

    fn place(&self, x: u32, y: u32) -> usize {
        (self.offset + y * (self.width * 4 + self.padding) + x * 4) as usize
    }

    fn set(&mut self, x: u32, y: u32, [red, green, blue]: [u8; 3]) {
        let place = self.place(x, y);
        let bytes = match self.format {
            PixelFormat::Rgba | PixelFormat::Rgbx => [red, green, blue],
            PixelFormat::Bgra | PixelFormat::Bgrx => [blue, green, red],
        };
        self.bytes[place..place + 3].copy_from_slice(&bytes);
    }

    fn get(&self, x: u32, y: u32) -> [u8; 3] {
        let place = self.place(x, y);
        let [a, b, c] = [
            self.bytes[place],
            self.bytes[place + 1],
            self.bytes[place + 2],
        ];
        match self.format {
            PixelFormat::Rgba | PixelFormat::Rgbx => [a, b, c],
            PixelFormat::Bgra | PixelFormat::Bgrx => [c, b, a],
        }
    }

    fn fill(&mut self, area: PixelBox, color: [u8; 3]) {
        for y in area.y..area.y + area.height {
            for x in area.x..area.x + area.width {
                self.set(x, y, color);
            }
        }
    }

    /// The picture a client would get: RGBA, opaque.
    fn rgba(&self) -> Vec<u8> {
        (0..self.height)
            .flat_map(|y| (0..self.width).map(move |x| (x, y)))
            .flat_map(|(x, y)| {
                let [red, green, blue] = self.get(x, y);
                [red, green, blue, 0xFF]
            })
            .collect()
    }
}

const fn area(x: u32, y: u32, width: u32, height: u32) -> PixelBox {
    PixelBox {
        x,
        y,
        width,
        height,
    }
}

/// A small generator, so that the same "noise" comes back on every run.
struct Noise(u64);

impl Noise {
    fn next(&mut self) -> u8 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 24) as u8
    }
}

/// One stream from buffer to history, the way the recorder wires it.
struct Pipeline {
    comparer: FrameComparer,
    encoder: Encoder,
    history: History,
    /// The time of the last frame pushed: "now" for reading.
    now_ns: i64,
}

impl Pipeline {
    fn new(limits: HistoryLimits, glow_depth: u32) -> Self {
        Self {
            comparer: FrameComparer::new(),
            encoder: Encoder::new(&[glow_depth]).expect("zstd"),
            history: History::new(limits, 1),
            now_ns: 0,
        }
    }

    fn encode(&mut self, screen: &Screen, at_ns: i64) -> Option<Encoded> {
        let update = self
            .comparer
            .compare(&screen.spec(), &screen.bytes)
            .expect("a valid buffer")?;
        let key = self.history.wants_key(0, at_ns);
        self.encoder.encode(0, &update, key).expect("zstd")
    }

    fn push(&mut self, screen: &Screen, at_ns: i64) -> Option<u64> {
        let encoded = self.encode(screen, at_ns)?;
        self.now_ns = at_ns;
        self.history.push(0, encoded, time(at_ns), 0)
    }

    fn pixels(&self, number: u64) -> Vec<u8> {
        self.history
            .picture(number, self.now_ns)
            .expect("the frame is kept")
            .decode()
            .expect("the frame decodes")
            .pixels
    }
}

fn time(at_ns: i64) -> FrameTime {
    FrameTime {
        monotonic_ns: at_ns,
        wall_ms: 1_700_000_000_000 + at_ns / 1_000_000,
    }
}

const ROOMY: HistoryLimits = HistoryLimits {
    seconds: 60,
    bytes: 64 * 1024 * 1024,
};

// ---------------------------------------------------------------- comparing

#[test]
fn the_first_frame_is_every_tile_and_an_identical_one_is_nothing() {
    let mut comparer = FrameComparer::new();
    let screen = Screen::new(130, 70);

    let first = comparer
        .compare(&screen.spec(), &screen.bytes)
        .expect("valid")
        .expect("nothing to compare with");
    assert!(first.fresh);
    assert_eq!(first.tiles, [0, 1, 2, 3, 4, 5], "3 columns, 2 rows");
    assert_eq!(first.pixels.len(), 130 * 70 * 4);

    assert_eq!(comparer.compare(&screen.spec(), &screen.bytes), Ok(None));
}

#[test]
fn one_changed_byte_is_found_in_the_right_tile_whatever_the_stride() {
    for (padding, offset) in [(0, 0), (12, 32), (256, 4096)] {
        let mut comparer = FrameComparer::new();
        let mut screen = Screen::with(200, 130, PixelFormat::Bgrx, padding, offset);
        let _ = comparer.compare(&screen.spec(), &screen.bytes);

        // The last column and the last row are cut tiles.
        for (x, y, tile) in [(0, 0, 0), (63, 64, 4), (64, 63, 1), (199, 129, 11)] {
            let place = screen.place(x, y);
            screen.bytes[place] ^= 1;
            let update = comparer
                .compare(&screen.spec(), &screen.bytes)
                .expect("valid")
                .expect("one byte changed");
            assert!(!update.fresh);
            assert_eq!(update.tiles, [tile], "({x}, {y})");
        }
    }
}

#[test]
fn padding_is_never_compared() {
    let mut comparer = FrameComparer::new();
    let mut screen = Screen::new(100, 80);
    let _ = comparer.compare(&screen.spec(), &screen.bytes);
    for y in 0..80 {
        let padding = screen.place(99, y) + 4;
        for byte in screen.bytes.iter_mut().skip(padding).take(12) {
            *byte = 0;
        }
    }
    assert_eq!(comparer.compare(&screen.spec(), &screen.bytes), Ok(None));
}

#[test]
fn a_new_size_or_byte_order_starts_over() {
    let mut comparer = FrameComparer::new();
    let small = Screen::new(100, 80);
    let large = Screen::new(101, 80);
    let mut swapped = Screen::new(101, 80);
    swapped.format = PixelFormat::Rgbx;
    for screen in [&small, &large, &swapped] {
        let update = comparer.compare(&screen.spec(), &screen.bytes);
        assert!(update.expect("valid").expect("starts over").fresh);
    }
}

#[test]
fn a_buffer_that_is_too_short_is_refused_and_changes_nothing() {
    let mut comparer = FrameComparer::new();
    let mut screen = Screen::new(100, 80);
    let _ = comparer.compare(&screen.spec(), &screen.bytes);
    screen.set(5, 5, [1, 2, 3]);
    let cut = &screen.bytes[..screen.bytes.len() - 100];
    assert!(matches!(
        comparer.compare(&screen.spec(), cut),
        Err(FrameError::BufferTooSmall { .. })
    ));
    // The change is still found by the next good buffer.
    let update = comparer.compare(&screen.spec(), &screen.bytes);
    assert_eq!(update.expect("valid").expect("changed").tiles, [0]);
}

// ------------------------------------------------------------ the round trip

#[test]
fn every_picture_comes_back_byte_for_byte() {
    for format in [
        PixelFormat::Bgrx,
        PixelFormat::Rgbx,
        PixelFormat::Bgra,
        PixelFormat::Rgba,
    ] {
        let mut pipeline = Pipeline::new(ROOMY, 20);
        let mut noise = Noise(7);
        let mut screen = Screen::with(333, 201, format, 8, 16);
        let mut expected = Vec::new();
        for step in 0..40_u32 {
            match step % 4 {
                // A block of noise somewhere: stored whole.
                0 => {
                    let (x, y) = (step * 7 % 280, step * 5 % 150);
                    for dy in 0..50 {
                        for dx in 0..50 {
                            let color = [noise.next(), noise.next(), noise.next()];
                            screen.set(x + dx, y + dy, color);
                        }
                    }
                }
                // Everything fades by one or two levels, wrapping included:
                // stored as a difference.
                1 | 2 => {
                    for y in 0..201 {
                        for x in 0..333 {
                            let faded = screen.get(x, y).map(|level| level.wrapping_add(2));
                            screen.set(x, y, faded);
                        }
                    }
                }
                // One pixel.
                _ => screen.set(step * 8, step * 4, [step as u8, 0, 255]),
            }
            let number = pipeline
                .push(&screen, i64::from(step) * SECOND)
                .expect("changed");
            expected.push((number, screen.rgba()));
        }
        for (number, pixels) in expected {
            assert!(
                pipeline.pixels(number) == pixels,
                "{format:?}: frame {number} differs"
            );
        }
    }
}

#[test]
fn a_fade_is_stored_as_a_difference_and_stays_small() {
    let mut pipeline = Pipeline::new(ROOMY, 0);
    let mut noise = Noise(3);
    let mut screen = Screen::new(256, 256);
    for y in 0..256 {
        for x in 0..256 {
            let color = [noise.next() / 2, noise.next() / 2, noise.next() / 2];
            screen.set(x, y, color);
        }
    }
    let _ = pipeline.push(&screen, 0);
    for y in 0..256 {
        for x in 0..256 {
            let faded = screen.get(x, y).map(|level| level + 1);
            screen.set(x, y, faded);
        }
    }
    let encoded = pipeline.encode(&screen, SECOND).expect("changed");
    assert!(!encoded.key);
    // The same noise stored whole would not compress at all (196 KB).
    assert!(encoded.block.len() < 2000, "{} bytes", encoded.block.len());
    assert_eq!(encoded.change.step, 1);
    assert_eq!(encoded.change.pixels, 256 * 256);
}

#[test]
fn a_change_of_the_padding_byte_alone_is_no_frame() {
    let mut pipeline = Pipeline::new(ROOMY, 0);
    let mut screen = Screen::new(128, 128);
    assert!(pipeline.push(&screen, 0).is_some());
    let place = screen.place(70, 70) + 3;
    screen.bytes[place] = 0x12;
    assert!(pipeline.encode(&screen, SECOND).is_none());

    // Beside a real change it does not add a tile either.
    let place = screen.place(0, 127) + 3;
    screen.bytes[place] = 0x34;
    screen.set(70, 70, [1, 2, 3]);
    let number = pipeline.push(&screen, 2 * SECOND).expect("changed");
    assert_eq!(pipeline.pixels(number), screen.rgba());
}

#[test]
fn a_damaged_block_is_an_error_not_a_picture() {
    let mut pipeline = Pipeline::new(ROOMY, 0);
    let screen = Screen::new(128, 128);
    let mut encoded = pipeline.encode(&screen, 0).expect("first");
    let mut bytes = encoded.block.to_vec();
    let middle = bytes.len() / 2;
    bytes.truncate(middle);
    encoded.block = bytes.into();
    let number = pipeline
        .history
        .push(0, encoded, time(0), 0)
        .expect("kept as given");
    assert!(matches!(
        pipeline
            .history
            .picture(number, pipeline.now_ns)
            .expect("kept")
            .decode(),
        Err(RecordingError::Zstd(_))
    ));
}

// ---------------------------------------------------------- the change index

#[test]
fn the_boxes_are_tight_and_neighbors_share_one() {
    let mut pipeline = Pipeline::new(ROOMY, 0);
    let mut screen = Screen::new(640, 640);
    screen.fill(area(0, 0, 640, 640), [200, 200, 200]);
    let first = pipeline.encode(&screen, 0).expect("first");
    assert!(first.first && first.key);
    assert!(first.change.boxes.is_empty(), "nothing to compare with");
    pipeline.history.push(0, first, time(0), 0);

    // Across four tiles, and one far away.
    screen.fill(area(60, 60, 20, 10), [0, 200, 200]);
    screen.fill(area(500, 600, 3, 4), [200, 90, 200]);
    let change = pipeline.encode(&screen, SECOND).expect("changed").change;
    assert_eq!(change.boxes, [area(60, 60, 20, 10), area(500, 600, 3, 4)]);
    assert_eq!(change.pixels, 200 + 12);
    assert_eq!(change.step, 200);
}

#[test]
fn a_change_in_many_places_is_described_with_a_bounded_number_of_boxes() {
    let mut pipeline = Pipeline::new(ROOMY, 0);
    let mut screen = Screen::new(1280, 1280);
    screen.fill(area(0, 0, 1280, 1280), [9, 9, 9]);
    let _ = pipeline.push(&screen, 0);
    // Every second tile in both directions: none touches another.
    for row in 0..10 {
        for column in 0..10 {
            screen.fill(
                area(column * 2 * TILE + 3, row * 2 * TILE + 3, 5, 5),
                [99, 9, 9],
            );
        }
    }
    let change = pipeline.encode(&screen, SECOND).expect("changed").change;
    assert_eq!(change.boxes.len(), MAX_BOXES);
    assert_eq!(change.pixels, 100 * 25);
    // Nothing is left out: every changed pixel is inside some box.
    for row in 0..10 {
        for column in 0..10 {
            let (x, y) = (column * 2 * TILE + 3, row * 2 * TILE + 3);
            assert!(change.boxes.iter().any(|joined| joined.x <= x
                && joined.y <= y
                && x + 5 <= joined.x + joined.width
                && y + 5 <= joined.y + joined.height));
        }
    }
}

#[test]
fn the_glow_is_stored_but_not_reported_and_only_inside_its_strips() {
    const DEPTH: u32 = 48;
    let mut pipeline = Pipeline::new(ROOMY, DEPTH);
    let mut screen = Screen::new(400, 300);
    screen.fill(area(0, 0, 400, 300), [100, 100, 100]);
    let _ = pipeline.push(&screen, 0);

    // The whole frame breathes by the largest step the glow takes.
    let glow = 100 + GLOW_STEP;
    for strip in [
        area(0, 0, 400, DEPTH),
        area(0, 300 - DEPTH, 400, DEPTH),
        area(0, 0, DEPTH, 300),
        area(400 - DEPTH, 0, DEPTH, 300),
    ] {
        screen.fill(strip, [glow; 3]);
    }
    let encoded = pipeline.encode(&screen, SECOND).expect("pixels moved");
    assert_eq!(encoded.change, Default::default(), "a still screen");
    let number = pipeline.history.push(0, encoded, time(SECOND), 0);
    assert_eq!(pipeline.pixels(number.expect("kept")), screen.rgba());

    // The same step one pixel further in is a change.
    screen.set(DEPTH, 150, [glow; 3]);
    let change = pipeline.encode(&screen, 2 * SECOND).expect("moved").change;
    assert_eq!(change.boxes, [area(DEPTH, 150, 1, 1)]);
    assert_eq!((change.pixels, change.step), (1, GLOW_STEP));

    // A larger step inside a strip is one too: the clock in the top bar.
    screen.fill(area(0, 0, 400, DEPTH), [glow + 1; 3]);
    screen.fill(area(180, 8, 30, 12), [255; 3]);
    let change = pipeline.encode(&screen, 3 * SECOND).expect("moved").change;
    assert_eq!(change.boxes, [area(180, 8, 30, 12)]);
    assert_eq!(change.pixels, 360);
}

// --------------------------------------------------------------- the history

/// A frame that takes `bytes` in the history and says nothing.
fn stored(key: bool, bytes: usize) -> Encoded {
    Encoded {
        width: 64,
        height: 64,
        key,
        first: false,
        change: Default::default(),
        block: vec![0; bytes].into(),
    }
}

#[test]
fn the_time_limit_keeps_the_whole_window_and_what_was_on_screen_before_it() {
    let limits = HistoryLimits {
        seconds: 20,
        bytes: ROOMY.bytes,
    };
    let mut pipeline = Pipeline::new(limits, 0);
    let mut screen = Screen::new(64, 64);
    let mut last = 0;
    for second in 0..100_i64 {
        screen.set(second as u32 % 64, 3, [second as u8, 1, 1]);
        last = pipeline.push(&screen, second * SECOND).expect("changed");
    }
    let now = 99 * SECOND;
    let entries = pipeline.history.entries(now);
    // 79 s to 99 s is the window; 78 was on the screen when it began.
    assert_eq!(entries.len(), 22);
    assert_eq!(entries[0].at.monotonic_ns, 78 * SECOND);
    assert_eq!(entries.last().expect("entries").number, last);
    assert_eq!(pipeline.pixels(last), screen.rgba());
    // Every frame shown can be rebuilt, and the oldest are really gone.
    for entry in &entries {
        assert!(pipeline.history.picture(entry.number, now).is_some());
    }
    assert!(pipeline.history.picture(1, now).is_none());
    // Held, but older than the frame before the window: hidden like in the
    // index.
    assert!(
        pipeline
            .history
            .picture(entries[0].number - 1, now)
            .is_none()
    );
}

#[test]
fn a_clip_rebuilds_every_frame_it_shows_from_its_own_blocks() {
    let mut pipeline = Pipeline::new(ROOMY, 0);
    let mut screen = Screen::new(64, 64);
    let mut pictures = Vec::new();
    // One frame a second for 30 s: a full picture at 0, 10 and 20 s.
    for second in 0..30_i64 {
        screen.set(second as u32, 5, [second as u8 + 1, 2, 3]);
        let number = pipeline.push(&screen, second * SECOND).expect("changed");
        pictures.push((number, screen.rgba()));
    }
    let now = 29 * SECOND;
    let clip = pipeline.history.clip(5, now);
    // The window is 24 s to 29 s; 23 s was on the screen when it began, and
    // it builds on the full picture of 20 s.
    let shown: Vec<_> = clip.iter().filter(|frame| !frame.before).collect();
    assert_eq!(shown.len(), 7);
    assert_eq!(shown[0].entry.at.monotonic_ns, 23 * SECOND);
    assert_eq!(clip[0].entry.at.monotonic_ns, 20 * SECOND);
    assert!(clip[0].entry.key && clip[0].before);
    assert_eq!(clip.len(), 10);
    // Each one rebuilt from the clip alone, as a reader of a file would.
    for (at, frame) in clip.iter().enumerate() {
        let key = clip[..=at]
            .iter()
            .rposition(|frame| frame.entry.key)
            .expect("a key");
        let blocks = clip[key..=at]
            .iter()
            .map(|frame| frame.block.clone())
            .collect();
        let picture = StoredPicture::from_blocks(frame.entry.clone(), blocks)
            .decode()
            .expect("decodes");
        let expected = &pictures
            .iter()
            .find(|(number, _)| *number == frame.entry.number)
            .expect("pushed")
            .1;
        assert_eq!(&picture.pixels, expected, "frame {}", frame.entry.number);
    }
    // A clip longer than the history gives what the history holds.
    assert_eq!(
        pipeline.history.clip(600, now).len(),
        pipeline.history.entries(now).len()
    );
    assert!(History::new(ROOMY, 2).clip(5, now).is_empty());
}

#[test]
fn a_still_screen_keeps_its_picture_however_old_it_is() {
    let mut pipeline = Pipeline::new(ROOMY, 0);
    let mut screen = Screen::new(100, 100);
    let _ = pipeline.push(&screen, 0);
    screen.set(1, 1, [1, 2, 3]);
    let number = pipeline.push(&screen, SECOND).expect("changed");

    let an_hour_later = 3600 * SECOND;
    pipeline.history.trim(an_hour_later);
    let entries = pipeline.history.entries(an_hour_later);
    assert_eq!(entries.len(), 1, "only what is still on the screen");
    assert_eq!(entries[0].number, number);
    assert_eq!(pipeline.pixels(number), screen.rgba());

    // The next change starts a segment, and the old one leaves with time.
    screen.set(2, 2, [3, 2, 1]);
    let next = pipeline.push(&screen, an_hour_later).expect("changed");
    let entries = pipeline.history.entries(an_hour_later);
    assert!(entries.last().expect("entries").key);
    pipeline.history.trim(an_hour_later + 61 * SECOND);
    assert!(
        pipeline
            .history
            .picture(number, an_hour_later + 61 * SECOND)
            .is_none()
    );
    assert_eq!(pipeline.pixels(next), screen.rgba());
}

#[test]
fn the_byte_limit_holds_and_takes_the_oldest_first() {
    const MB: usize = 1024 * 1024;
    let mut history = History::new(
        HistoryLimits {
            seconds: 60,
            bytes: 16 * MB,
        },
        2,
    );
    // A still monitor: one small picture, older than everything else.
    let still = history
        .push(1, stored(true, 1000), time(0), 0)
        .expect("kept");
    let mut numbers = Vec::new();
    for frame in 0..200_i64 {
        let at = frame * SECOND / 15;
        let key = history.wants_key(0, at);
        numbers.push(
            history
                .push(0, stored(key, MB / 2), time(at), 0)
                .expect("fits"),
        );
        assert!(history.bytes() <= 16 * MB, "{} bytes", history.bytes());
    }
    let last = *numbers.last().expect("frames");
    let now = 199 * SECOND / 15;
    assert!(history.picture(last, now).is_some());
    assert!(
        history.picture(numbers[0], now).is_none(),
        "the oldest left"
    );
    assert!(
        history.picture(still, now).is_some(),
        "the still monitor's only picture stays"
    );
    // More than half the limit is in use: one segment leaves, not everything.
    assert!(history.bytes() > 8 * MB);
}

#[test]
fn a_picture_larger_than_the_limit_is_refused_and_the_next_one_starts_over() {
    let limits = HistoryLimits {
        seconds: 60,
        bytes: 100_000,
    };
    let mut history = History::new(limits, 1);
    assert_eq!(history.push(0, stored(true, 200_000), time(0), 0), None);
    assert_eq!(history.bytes(), 0);
    assert!(history.wants_key(0, SECOND));
    // A frame that builds on the lost picture cannot be kept.
    assert_eq!(history.push(0, stored(false, 10), time(SECOND), 0), None);
    assert!(history.entries(SECOND).is_empty());
    let next = history.push(0, stored(true, 10), time(2 * SECOND), 0);
    assert!(next.is_some());
}

#[test]
fn the_index_orders_streams_by_time_and_counts_what_was_lost() {
    let mut history = History::new(ROOMY, 2);
    let a = history.push(0, stored(true, 10), time(5 * SECOND), 0);
    let b = history.push(1, stored(true, 10), time(4 * SECOND), 0);
    let c = history.push(0, stored(false, 10), time(6 * SECOND), 3);
    let entries = history.entries(7 * SECOND);
    let seen: Vec<_> = entries
        .iter()
        .map(|entry| (Some(entry.number), entry.track, entry.lost))
        .collect();
    assert_eq!(seen, [(b, 1, 0), (a, 0, 0), (c, 0, 3)]);
    assert_eq!(entries[0].at.wall_ms, 1_700_000_004_000);
}
