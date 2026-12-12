//! Jogo falso XWayland: tela cheia, grab com confinamento, cursor invisível e ponteiro
//! recentralizado a cada movimento (o "mouse look" clássico de SDL/Wine).

use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    AtomEnum, ConnectionExt, CreateWindowAux, EventMask, GrabMode, GrabStatus, PropMode,
    WindowClass,
};
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{COPY_DEPTH_FROM_PARENT, CURRENT_TIME};

use crate::report;

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let (connection, screen) = x11rb::connect(None)?;
    let screen = &connection.setup().roots[screen];
    // Pequena no canto: o KWin a põe em tela cheia no primeiro monitor, o do ponteiro.
    let (width, height) = (640u16, 480u16);
    let window = connection.generate_id()?;
    let events = EventMask::EXPOSURE
        | EventMask::FOCUS_CHANGE
        | EventMask::ENTER_WINDOW
        | EventMask::LEAVE_WINDOW
        | EventMask::STRUCTURE_NOTIFY
        | EventMask::POINTER_MOTION
        | EventMask::BUTTON_PRESS;
    connection.create_window(
        COPY_DEPTH_FROM_PARENT,
        window,
        screen.root,
        0,
        0,
        width,
        height,
        0,
        WindowClass::INPUT_OUTPUT,
        screen.root_visual,
        &CreateWindowAux::new()
            .background_pixel(screen.black_pixel)
            .event_mask(events),
    )?;
    let atom = |name: &str| -> Result<u32, Box<dyn std::error::Error>> {
        Ok(connection
            .intern_atom(false, name.as_bytes())?
            .reply()?
            .atom)
    };
    connection.change_property32(
        PropMode::REPLACE,
        window,
        atom("_NET_WM_STATE")?,
        AtomEnum::ATOM,
        &[atom("_NET_WM_STATE_FULLSCREEN")?],
    )?;
    connection.change_property8(
        PropMode::REPLACE,
        window,
        AtomEnum::WM_CLASS,
        AtomEnum::STRING,
        b"toolbox-jogo-x11\0toolbox-jogo-x11\0",
    )?;
    connection.map_window(window)?;
    // Cursor invisível: bitmap vazio.
    let pixmap = connection.generate_id()?;
    connection.create_pixmap(1, pixmap, window, 1, 1)?;
    let gc = connection.generate_id()?;
    connection.create_gc(gc, pixmap, &Default::default())?;
    connection.poly_fill_rectangle(
        pixmap,
        gc,
        &[x11rb::protocol::xproto::Rectangle {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        }],
    )?;
    let cursor = connection.generate_id()?;
    connection.create_cursor(cursor, pixmap, pixmap, 0, 0, 0, 0, 0, 0, 0, 0)?;
    connection.flush()?;

    // O KWin redimensiona para um monitor: o centro vem da geometria da janela, não da raiz.
    let mut center = ((width / 2) as i16, (height / 2) as i16);
    let end = Instant::now() + Duration::from_secs(30);
    let mut grabbed = false;
    let mut ready = false;
    let mut focused = 0;
    while Instant::now() < end {
        // Só no teste: o laço de um jogo também roda a cada quadro.
        std::thread::sleep(Duration::from_millis(5));
        if !grabbed && ready {
            std::thread::sleep(Duration::from_millis(200));
            let geometry = connection.get_geometry(window)?.reply()?;
            center = ((geometry.width / 2) as i16, (geometry.height / 2) as i16);
            let origin = connection
                .translate_coordinates(window, geometry.root, 0, 0)?
                .reply()?;
            let pointer = connection.query_pointer(geometry.root)?.reply()?;
            report(format_args!(
                "geometry {}x{} em {},{}; ponteiro em {},{}",
                geometry.width,
                geometry.height,
                origin.dst_x,
                origin.dst_y,
                pointer.root_x,
                pointer.root_y
            ));
            let mask = EventMask::POINTER_MOTION | EventMask::BUTTON_PRESS;
            let status = connection
                .grab_pointer(
                    false,
                    window,
                    mask,
                    GrabMode::ASYNC,
                    GrabMode::ASYNC,
                    window,
                    cursor,
                    CURRENT_TIME,
                )?
                .reply()?
                .status;
            if status == GrabStatus::SUCCESS {
                grabbed = true;
                connection.warp_pointer(x11rb::NONE, window, 0, 0, 0, 0, center.0, center.1)?;
                connection.flush()?;
                report(format_args!("grabbed"));
            }
        }
        let focus = connection.get_input_focus()?.reply()?.focus;
        if focus != focused {
            focused = focus;
            report(format_args!("focus-is-game {}", focus == window));
        }
        while let Some(event) = connection.poll_for_event()? {
            match event {
                Event::Expose(_) if !ready => {
                    ready = true;
                    report(format_args!("ready {width}x{height}"));
                }
                Event::MotionNotify(motion) => {
                    let (dx, dy) = (motion.event_x - center.0, motion.event_y - center.1);
                    report(format_args!("motion {},{}", motion.event_x, motion.event_y));
                    if (dx, dy) != (0, 0) {
                        report(format_args!("rel {dx},{dy}"));
                        connection.warp_pointer(
                            x11rb::NONE,
                            window,
                            0,
                            0,
                            0,
                            0,
                            center.0,
                            center.1,
                        )?;
                        connection.flush()?;
                    }
                }
                Event::ButtonPress(press) => report(format_args!("button {}", press.detail)),
                Event::FocusIn(focus) => report(format_args!("kbd-enter {:?}", focus.mode)),
                Event::FocusOut(focus) => report(format_args!("kbd-leave {:?}", focus.mode)),
                Event::EnterNotify(_) => report(format_args!("enter")),
                Event::LeaveNotify(_) => report(format_args!("leave")),
                _ => {}
            }
        }
    }
    Ok(())
}
