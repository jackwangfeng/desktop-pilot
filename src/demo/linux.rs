use super::*;
use desktop_pilot::backend::{display, monotonic_ns};
use x11rb::{
    connection::Connection,
    protocol::{Event, xproto::*},
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};
struct Surface {
    c: RustConnection,
    buffer: Pixmap,
    g: Gcontext,
    fonts: [Font; 2],
}
impl Canvas for Surface {
    fn rect(&self, x: i16, y: i16, width: u16, height: u16, color: u32) {
        self.c
            .change_gc(self.g, &ChangeGCAux::new().foreground(color))
            .unwrap();
        self.c
            .poly_fill_rectangle(
                self.buffer,
                self.g,
                &[Rectangle {
                    x,
                    y,
                    width,
                    height,
                }],
            )
            .unwrap();
    }
    fn text(&self, x: i16, y: i16, s: &str, color: u32, big: bool) {
        self.c
            .change_gc(
                self.g,
                &ChangeGCAux::new()
                    .foreground(color)
                    .font(self.fonts[big as usize]),
            )
            .unwrap();
        let mut items = vec![s.len() as u8, 0];
        items.extend(s.as_bytes());
        self.c
            .poly_text8(self.buffer, self.g, x, y, &items)
            .unwrap();
    }
}
pub fn window(title: &str, slow: bool) -> Result<bool, Box<dyn std::error::Error>> {
    let (c, i) = x11rb::connect(Some(&display()?))?;
    let screen = &c.setup().roots[i];
    let w = c.generate_id()?;
    let g = c.generate_id()?;
    c.create_window(
        screen.root_depth,
        w,
        screen.root,
        120,
        110,
        480,
        280,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new()
            .background_pixel(screen.white_pixel)
            .event_mask(EventMask::EXPOSURE | EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE),
    )?
    .check()?;
    c.change_property8(
        PropMode::REPLACE,
        w,
        AtomEnum::WM_NAME,
        AtomEnum::STRING,
        title.as_bytes(),
    )?;
    let fonts = [c.generate_id()?, c.generate_id()?];
    for (id, name) in fonts.into_iter().zip([
        "-*-helvetica-medium-r-normal--16-*-*-*-*-*-iso8859-1",
        "-*-helvetica-bold-r-normal--24-*-*-*-*-*-iso8859-1",
    ]) {
        if c.open_font(id, name.as_bytes())?.check().is_err() {
            c.open_font(id, b"fixed")?.check()?;
        }
    }
    c.create_gc(g, w, &CreateGCAux::new())?;
    // Publish the frame with one CopyArea so observers cannot see half a redraw.
    let buffer = c.generate_id()?;
    c.create_pixmap(screen.root_depth, buffer, w, 480, 280)?
        .check()?;
    c.map_window(w)?;
    c.flush()?;
    let s = Surface {
        c,
        buffer,
        g,
        fonts,
    };
    let present = |done| -> Result<(), Box<dyn std::error::Error>> {
        draw(&s, done);
        s.c.copy_area(buffer, w, g, 0, 0, 0, 0, 480, 280)?;
        s.c.flush()?;
        Ok(())
    };
    let mut done = false;
    let mut pressed = false;
    let mut ready = false;
    loop {
        match s.c.wait_for_event()? {
            Event::Expose(_) => {
                present(done)?;
                s.c.get_input_focus()?.reply()?;
                if !ready {
                    println!("ready {} {}", w, monotonic_ns());
                    ready = true;
                }
            }
            Event::ButtonPress(e) => pressed = e.detail == 1 && hit(e.event_x, e.event_y, done),
            Event::ButtonRelease(e) => {
                if !pressed || e.detail != 1 || !hit(e.event_x, e.event_y, done) {
                    if interactive() {
                        pressed = false;
                        continue;
                    }
                    return Ok(false);
                }
                if interactive() {
                    pressed = false;
                    done = !done;
                    present(done)?;
                    continue;
                }
                if slow {
                    present(true)?;
                    std::thread::sleep(Duration::from_millis(900));
                }
                s.c.destroy_window(w)?.check()?;
                if !slow {
                    println!("closed {}", monotonic_ns());
                }
                return Ok(true);
            }
            _ => {}
        }
    }
}
