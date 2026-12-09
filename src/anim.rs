//! Small ambient animations for the details panel, one scene per kind of service.
//!
//! Every frame is a pure function of a tick counter, so nothing is stored
//! between draws. A stopped container gets a frozen, dimmed frame.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};

/// Colour that faded-out parts blend towards (the panel border colour).
const BASE: Color = Color::Rgb(62, 68, 85);
/// Largest area a scene uses; it is centred in whatever room is left.
const MAX_W: u16 = 66;
const MAX_H: u16 = 12;

#[derive(Clone, Copy)]
pub enum Scene {
    Sql,
    Documents,
    KeyValue,
    Queue,
    Cache,
    Ship,
}

impl Scene {
    pub fn of(service_id: Option<&str>) -> Scene {
        match service_id {
            Some("postgres" | "mysql" | "mariadb" | "clickhouse") => Scene::Sql,
            Some("mongodb" | "neo4j" | "qdrant") => Scene::Documents,
            Some("redis" | "valkey") => Scene::KeyValue,
            Some("rabbitmq" | "kafka" | "mailpit") => Scene::Queue,
            Some("memcached") => Scene::Cache,
            _ => Scene::Ship,
        }
    }
}

pub fn draw(buf: &mut Buffer, area: Rect, scene: Scene, color: Color, tick: u64, live: bool) {
    let w = area.width.min(MAX_W);
    let h = area.height.min(MAX_H);
    if w < 30 || h < 5 {
        return;
    }
    let area = Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h);
    let mut c = Canvas { buf, area, color, live };
    // Offset so look-back maths never underflows; a stopped container holds one frame.
    let t = if live { tick + 1_000 } else { 1_037 };
    match scene {
        Scene::Sql => sql(&mut c, t),
        Scene::Documents => documents(&mut c, t),
        Scene::KeyValue => key_value(&mut c, t),
        Scene::Queue => queue(&mut c, t),
        Scene::Cache => cache(&mut c, t),
        Scene::Ship => ship(&mut c, t),
    }
}

struct Canvas<'a> {
    buf: &'a mut Buffer,
    area: Rect,
    color: Color,
    live: bool,
}

impl Canvas<'_> {
    fn w(&self) -> i32 {
        self.area.width as i32
    }

    fn h(&self) -> i32 {
        self.area.height as i32
    }

    /// Write `s` at (x, y) relative to the scene, `k` from 0 (faded) to 1 (full colour).
    fn put(&mut self, x: i32, y: i32, s: &str, k: f32) {
        if y < 0 || y >= self.h() {
            return;
        }
        let k = if self.live { k } else { k * 0.4 };
        let style = Style::new().fg(mix(BASE, self.color, k));
        for (i, ch) in s.chars().enumerate() {
            let cx = x + i as i32;
            if cx < 0 || cx >= self.w() {
                continue;
            }
            let pos = (self.area.x + cx as u16, self.area.y + y as u16);
            if let Some(cell) = self.buf.cell_mut(pos) {
                cell.set_char(ch).set_style(style);
            }
        }
    }
}

fn mix(a: Color, b: Color, k: f32) -> Color {
    let k = k.clamp(0.0, 1.0);
    match (a, b) {
        (Color::Rgb(r1, g1, b1), Color::Rgb(r2, g2, b2)) => {
            let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * k).round() as u8;
            Color::Rgb(l(r1, r2), l(g1, g2), l(b1, b2))
        }
        _ => b,
    }
}

/// splitmix64: cheap, well-mixed pseudo-randomness from a seed.
fn hash(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

fn hash2(a: u64, b: u64) -> u64 {
    hash(a ^ hash(b))
}

// ------------------------------------------------------------------ scenes

/// A disk cylinder with blinking bands, wired to a table whose rows stream in
/// while a scan line sweeps them.
fn sql(c: &mut Canvas, t: u64) {
    let (w, h) = (c.w(), c.h());
    let bands = ((h - 1) / 2).clamp(1, 4);
    let cyl_h = bands * 2 + 1;
    let y0 = (h - cyl_h) / 2;
    let active = ((t / 6) % bands as u64) as i32;
    c.put(0, y0, "╭─────────╮", 0.6);
    for b in 0..bands {
        let y = y0 + 1 + b * 2;
        c.put(0, y, "│", 0.6);
        c.put(10, y, "│", 0.6);
        for i in 0..7 {
            let k = if b != active {
                0.3
            } else if hash2(t / 2, (b * 7 + i) as u64).is_multiple_of(3) {
                1.0
            } else {
                0.7
            };
            c.put(2 + i, y, "▪", k);
        }
        c.put(0, y + 1, if b == bands - 1 { "╰─────────╯" } else { "├─────────┤" }, 0.6);
    }

    // The wire: a packet travels one way, then back (write, then read).
    let mid = y0 + cyl_h / 2;
    let (lx, len) = (12, 5);
    c.put(lx, mid, &"┄".repeat(len as usize), 0.35);
    let step = (t % len as u64) as i32;
    let pos = if (t / len as u64).is_multiple_of(2) { step } else { len - 1 - step };
    c.put(lx + pos, mid, "●", 1.0);

    let tx = lx + len + 1;
    let tw = w - tx;
    if tw < 18 {
        return;
    }
    c.put(tx, 0, "   id  key       value", 0.55);
    c.put(tx, 1, &"─".repeat(tw as usize), 0.3);
    let rows = h - 2;
    if rows < 1 {
        return;
    }
    let scroll = t / 8;
    let fresh = (t % 8) as f32 / 8.0;
    let scan = ((t / 2) % rows as u64) as i32;
    let bar_room = (tw - 22).max(1) as u64;
    for i in 0..rows {
        let r = scroll + i as u64;
        let seed = hash(r);
        let bar = "▇".repeat(1 + (seed >> 40) as usize % bar_room as usize);
        let line = format!("{:>5}  {:08x}  {bar}", r % 100_000, seed as u32);
        let k = if i == rows - 1 {
            1.0 - fresh * 0.5
        } else if i == scan {
            0.95
        } else {
            0.4
        };
        c.put(tx, 2 + i, &line, k);
        if i == scan {
            c.put(tx, 2 + i, "▸", 1.0);
        }
    }
}

/// Documents drift up from the collection like bubbles.
fn documents(c: &mut Canvas, t: u64) {
    let (w, h) = (c.w(), c.h());
    c.put(0, h - 1, &"▁".repeat(w as usize), 0.35);
    const GLYPHS: [&str; 5] = ["{ }", "{•}", "{:}", "[ ]", "{…}"];
    let n = (w * h / 28).max(6) as u64;
    let period = (h + 2) as u64;
    for j in 0..n {
        let r = hash(j + 7);
        let x = (r % (w - 3).max(1) as u64) as i32;
        let speed = 1 + (r >> 8) % 3;
        let y = h - 2 - (((t * speed) / 5 + (r >> 16) % period) % period) as i32;
        let k = 0.25 + 0.75 * (y.max(0) as f32 / h as f32);
        c.put(x, y, GLYPHS[(r >> 24) as usize % GLYPHS.len()], k);
    }
}

/// A memory map where keys light up on access and cool down, over an ops/sec sparkline.
fn key_value(c: &mut Canvas, t: u64) {
    let (w, h) = (c.w(), c.h());
    let cols = (w / 2) as u64;
    let rows = (h - 2) as u64;
    let cells = cols * rows;
    let hit = |cell: u64, tick: u64| hash2(cell, tick).is_multiple_of(40);
    const FADE: u64 = 10;
    for cell in 0..cells {
        let heat = (0..FADE).find(|&k| hit(cell, t - k)).map_or(0.0, |k| 1.0 - k as f32 / FADE as f32);
        let (x, y) = ((cell % cols) as i32 * 2, (cell / cols) as i32);
        c.put(x, y, "■", 0.15 + 0.85 * heat);
    }
    const LEVELS: [&str; 8] = ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
    let expected = (cells / 40).max(1) as f32;
    for x in 0..w {
        let at = t - (w - 1 - x) as u64;
        let ops = (0..cells).filter(|&cell| hit(cell, at)).count() as f32;
        let level = ((ops / expected - 0.5) * 6.0).clamp(0.0, 7.0) as usize;
        c.put(x, h - 1, LEVELS[level], 0.4 + 0.6 * (x as f32 / w as f32));
    }
}

/// Producer → exchange → queues → consumers, with messages flowing along.
fn queue(c: &mut Canvas, t: u64) {
    let (w, h) = (c.w(), c.h());
    let lanes = ((h + 1) / 3).clamp(1, 4);
    let mid = h / 2;
    let top = mid - (lanes - 1);
    let lane_y = |i: i32| top + i * 2;

    let ex = (w / 4).max(8);
    c.put(0, mid, "P", 1.0);
    for x in 2..ex - 1 {
        let moving = (x as u64 + 1_000 - t % 1_000).is_multiple_of(4);
        c.put(x, mid, if moving { "●" } else { "─" }, if moving { 1.0 } else { 0.35 });
    }
    c.put(ex - 1, mid, "▶", 0.6);
    c.put(ex, mid, "◆", 0.6 + 0.4 * ((t / 3) % 2) as f32);

    let bx = ex + 2;
    c.put(ex + 1, mid, "─", 0.35);
    if lanes > 1 {
        for y in lane_y(0)..=lane_y(lanes - 1) {
            c.put(bx, y, "│", 0.35);
        }
    }
    let qx = bx + 8;
    let slots = 8;
    let cx = w - 3;
    for i in 0..lanes {
        let y = lane_y(i);
        let joint = match (lanes, i) {
            (1, _) => "─",
            (_, 0) => "╭",
            (_, i) if i == lanes - 1 => "╰",
            _ => "├",
        };
        c.put(bx, y, joint, 0.35);
        let speed = 1 + hash(i as u64) % 2;
        // Messages arriving at the queue.
        for x in bx + 1..qx - 1 {
            let on = (x as u64 + 1_000 - (t * speed) % 1_000).is_multiple_of(3);
            c.put(x, y, if on { "●" } else { "─" }, if on { 0.9 } else { 0.35 });
        }
        // Queue depth rises and drains, each lane at its own pace.
        let phase = t as f32 * 0.06 + i as f32 * 1.7;
        let depth = ((phase.sin() * 0.5 + 0.5) * slots as f32).round() as i32;
        for s in 0..slots {
            let filled = s < depth;
            c.put(qx + s, y, if filled { "▮" } else { "▯" }, if filled { 0.85 } else { 0.25 });
        }
        // Messages leaving for the consumer.
        for x in qx + slots + 1..cx - 1 {
            let on = (x as u64 + 1_000 - (t * 2) % 1_000).is_multiple_of(5);
            c.put(x, y, if on { "●" } else { "─" }, if on { 0.9 } else { 0.35 });
        }
        c.put(cx - 1, y, "▶", 0.6);
        c.put(cx, y, &format!("C{}", i + 1), 1.0);
    }
    if lanes > 1 && (lanes - 1) % 2 == 1 {
        // An even lane count leaves the exchange between two lanes.
        c.put(bx, mid, "┤", 0.35);
    } else if lanes > 1 {
        c.put(bx, mid, "┼", 0.35);
    }
}

/// Slab classes fill up until the LRU evicts, then fill again.
fn cache(c: &mut Canvas, t: u64) {
    let (w, h) = (c.w(), c.h());
    const SIZES: [u32; 10] = [96, 120, 152, 192, 240, 304, 384, 480, 600, 752];
    let n = h.min(SIZES.len() as i32);
    let y0 = (h - n) / 2;
    let bw = w - 8;
    for i in 0..n {
        let r = hash(i as u64 + 3);
        let period = 40 + r % 60;
        let phase = (t + (r >> 8) % period) % period;
        let fill = (bw as u64 * phase / period) as i32;
        let y = y0 + i;
        c.put(0, y, &format!("{:>5}B", SIZES[i as usize]), 0.5);
        if phase < 2 {
            // Eviction flash.
            c.put(7, y, &"░".repeat(bw as usize), 1.0);
            continue;
        }
        for x in 0..bw {
            let (ch, k) = if x < fill - 1 {
                ("█", 0.45 + 0.35 * (x as f32 / bw as f32))
            } else if x == fill - 1 {
                ("█", 1.0)
            } else {
                ("·", 0.2)
            };
            c.put(7 + x, y, ch, k);
        }
    }
}

/// Containers stacked on a ship, bobbing on the waves (anything not recognised).
fn ship(c: &mut Canvas, t: u64) {
    let (w, h) = (c.w(), c.h());
    for x in 0..w {
        let (ch, k) = match (x as u64 + t / 2) % 6 {
            0 | 1 => ("~", 0.5),
            2 => ("∽", 0.4),
            _ => ("─", 0.3),
        };
        c.put(x, h - 1, ch, k);
    }
    let bob = ((t / 8) % 2) as i32;
    let hw = (w - 8).min(34);
    let hx = (w - hw) / 2;
    let hull_y = h - 2 - bob;
    c.put(hx, hull_y, &format!("▜{}▛", "▄".repeat(hw as usize - 2)), 0.8);
    let cols = (hw - 4) / 3;
    let max_stack = (hull_y - 1).clamp(1, 4) as u64;
    for col in 0..cols {
        let r = hash(col as u64 + 11);
        let stack = 1 + r % max_stack;
        for s in 0..stack {
            let k = 0.4 + 0.6 * ((hash2(col as u64, s) % 100) as f32 / 100.0);
            c.put(hx + 2 + col * 3, hull_y - 1 - s as i32, "▆▆", k);
        }
    }
}
