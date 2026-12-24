//! Read the regular selection on a dedicated Wayland connection. Never own or
//! replace it here. In particular, ignore primary (mouse) selections.
use kanso_launcher_core::clipboard::{preferred_type, Content, MAX_BYTES};
use std::{
    io::Read,
    os::{fd::AsFd, unix::net::UnixStream},
    time::{Duration, Instant},
};
use wayland_client::{
    delegate_noop, event_created_child,
    globals::{registry_queue_init, GlobalListContents},
    protocol::{wl_registry, wl_seat::WlSeat},
    Connection, Dispatch, QueueHandle,
};
use wayland_protocols_wlr::data_control::v1::client::{
    zwlr_data_control_device_v1::{self as device, ZwlrDataControlDeviceV1 as Device},
    zwlr_data_control_manager_v1::ZwlrDataControlManagerV1 as Manager,
    zwlr_data_control_offer_v1::{self as offer, ZwlrDataControlOfferV1 as Offer},
};

use gtk::{gdk_pixbuf::Pixbuf, gio, glib};

pub(super) struct Captured {
    pub content: Content,
    pub thumbnail: Option<Vec<u8>>,
}

struct Watch {
    tx: async_channel::Sender<Captured>,
    types: Vec<String>,
    finished: bool,
}

pub(super) fn watch(tx: async_channel::Sender<Captured>) {
    while run(tx.clone()).is_some() {
        std::thread::sleep(Duration::from_secs(2));
    }
}
fn run(tx: async_channel::Sender<Captured>) -> Option<()> {
    let conn = Connection::connect_to_env().ok()?;
    let (globals, mut queue) = registry_queue_init::<Watch>(&conn).ok()?;
    let q = queue.handle();
    let manager: Manager = globals.bind(&q, 1..=2, ()).ok()?;
    let seat: WlSeat = globals.bind(&q, 1..=1, ()).ok()?;
    let _device = manager.get_data_device(&seat, &q, ());
    let mut state = Watch {
        tx,
        types: vec![],
        finished: false,
    };
    while !state.finished && queue.blocking_dispatch(&mut state).is_ok() {}
    Some(())
}
delegate_noop!(Watch: ignore Manager);
delegate_noop!(Watch: ignore WlSeat);
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Watch {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<Offer, ()> for Watch {
    fn event(
        s: &mut Self,
        _: &Offer,
        e: offer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let offer::Event::Offer { mime_type } = e {
            s.types.push(mime_type)
        }
    }
}
impl Dispatch<Device, ()> for Watch {
    event_created_child!(Watch,Device,[device::EVT_DATA_OFFER_OPCODE => (Offer,())]);
    fn event(
        s: &mut Self,
        _: &Device,
        e: device::Event,
        _: &(),
        conn: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match e {
            device::Event::DataOffer { .. } => s.types.clear(),
            device::Event::Selection { id: Some(o) } => {
                if let Some(content) =
                    preferred_type(&s.types).and_then(|mime| receive(conn, &o, mime))
                {
                    let _ = s.tx.send_blocking(content);
                }
                o.destroy();
            }
            device::Event::PrimarySelection { id: Some(o) } => o.destroy(),
            device::Event::Finished => s.finished = true,
            _ => {}
        }
    }
}
fn receive(conn: &Connection, o: &Offer, mime: &str) -> Option<Captured> {
    let (mut input, output) = UnixStream::pair().ok()?;
    o.receive(mime.to_owned(), output.as_fd());
    drop(output);
    conn.flush().ok()?;
    let start = Instant::now();
    let mut bytes = Vec::new();
    let mut buf = [0; 16384];
    loop {
        input
            .set_read_timeout(Some(Duration::from_secs(2).checked_sub(start.elapsed())?))
            .ok()?;
        let n = input.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        if bytes.len() + n > MAX_BYTES {
            return None;
        }
        bytes.extend_from_slice(&buf[..n]);
    }
    let content = Content::parse(bytes, mime.eq_ignore_ascii_case("image/png"))?;
    // Validate and scale the untrusted full-size PNG away from GTK.
    let thumbnail = if let Content::Png(bytes) = &content {
        let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from(bytes.as_slice()));
        let pix =
            Pixbuf::from_stream_at_scale(&stream, 32, 32, true, gio::Cancellable::NONE).ok()?;
        Some(pix.save_to_bufferv("png", &[]).ok()?)
    } else {
        None
    };
    Some(Captured { content, thumbnail })
}
