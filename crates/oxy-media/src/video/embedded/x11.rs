use super::{NonZeroU32, RawWindowHandle, Rect};
use x11rb::{
    COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT,
    connection::Connection,
    protocol::{
        shape::{ConnectionExt as _, SK, SO},
        xproto::*,
    },
    rust_connection::RustConnection,
};

pub(super) struct Child {
    pub(super) id: NonZeroU32,
    // Dedicated connection. Disconnecting also destroys the entire subtree.
    display: RustConnection,
}

impl Child {
    pub(super) fn create(parent: RawWindowHandle) -> Result<Self, String> {
        let parent =
            match parent {
                RawWindowHandle::Xlib(h) => u32::try_from(h.window).map_err(|e| e.to_string())?,
                RawWindowHandle::Xcb(h) => h.window.get(),
                _ => return Err(
                    "Video needs an X11 or XWayland window. Start OxyViewer with the X11 backend."
                        .into(),
                ),
            };
        Self::connect(parent).map_err(|e| e.to_string())
    }

    fn connect(parent: u32) -> Result<Self, Box<dyn std::error::Error>> {
        let (display, _) = x11rb::connect(None)?;
        let id = NonZeroU32::new(display.generate_id()?).ok_or("Invalid video XID")?;
        display
            .create_window(
                COPY_DEPTH_FROM_PARENT,
                id.get(),
                parent,
                0,
                0,
                1,
                1,
                0,
                WindowClass::INPUT_OUTPUT,
                COPY_FROM_PARENT,
                &CreateWindowAux::new().background_pixel(0),
            )?
            .check()?;
        // Pass pointer events through to the regular Loupe controls.
        display
            .shape_rectangles(
                SO::SET,
                SK::INPUT,
                ClipOrdering::UNSORTED,
                id.get(),
                0,
                0,
                &[],
            )?
            .check()?;
        Ok(Self { id, display })
    }

    pub(super) fn place(&self, rect: Rect) -> Result<(), String> {
        self.resize(rect).map_err(|e| e.to_string())
    }

    fn resize(&self, rect: Rect) -> Result<(), x11rb::errors::ConnectionError> {
        let id = self.id.get();
        if rect.visible() {
            let changes = ConfigureWindowAux::new()
                .x(rect.x)
                .y(rect.y)
                .width(rect.width as u32)
                .height(rect.height as u32)
                .stack_mode(StackMode::ABOVE);
            self.display.configure_window(id, &changes)?;
            self.display.map_window(id)?;
        } else {
            self.display.unmap_window(id)?;
        }
        self.display.flush()
    }
}
