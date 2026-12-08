//! A Ratatui backend for desktop OpenGL 3.3, OpenGL ES 3.0 and WebGL 2.
//!
//! Supply a populated font database and a current glow context. The initial surface
//! size comes from the GL viewport. Call [`GlBackend::resize`] when the drawable
//! or canvas drawing buffer changes size, using physical pixels on both platforms.
//! On the web, populate the database with `Database::load_font_data` and construct
//! glow with `Context::from_webgl2_context`.
//!
//! Ratatui computes the cell diff. Draws, cursor changes, clears and scrolls
//! enqueue the affected cells. Flushing paints those cells into a retained
//! texture and presents it to the window or canvas. This also works with the
//! browser's default `preserveDrawingBuffer: false`.
//!
//! ```no_run
//! use ratatui_alacritty_next::GlBackend;
//! use ratatui_core::terminal::Terminal;
//!
//! # unsafe fn draw(gl: glow::Context, font_bytes: Vec<u8>) -> std::io::Result<()> {
//! let mut fonts = fontdb::Database::new();
//! fonts.load_font_data(font_bytes);
//! // SAFETY: the host keeps the context current through rendering and drop.
//! let backend = unsafe { GlBackend::new(fonts, gl)? };
//! let mut terminal = Terminal::new(backend)?;
//! terminal.draw(|frame| {
//!     frame.buffer_mut().set_string(0, 0, "Hello, terminal!", ratatui_core::style::Style::default());
//! })?;
//! // Swap the native window buffers, or return control to the browser.
//! # Ok(())
//! # }
//! ```
//!
//! The backend owns its GL objects. It uses texture unit zero, the viewport,
//! pixel-unpack, blending and rasterization state, and renders to the default
//! draw framebuffer. Applications sharing the context should set up their own
//! drawing state after a flush. Flush periodically to animate blinking text.

mod builtin_font;
mod color;
mod font;
mod grid;
mod renderer;

use std::{io, ops::Range, rc::Rc};

use glow::HasContext;
use ratatui_core::{
    backend::{Backend, ClearType, WindowSize},
    buffer::Cell,
    layout::{Position, Size},
};

use font::Fonts;
use grid::Grid;
use renderer::Renderer;

/// Renders Ratatui cell updates into a persistent GPU texture.
pub struct GlBackend {
    renderer: Renderer,
    grid: Grid,
    started: web_time::Instant,
}

impl GlBackend {
    /// Uses a 16 physical pixel font. Select a family with
    /// [`fontdb::Database::set_monospace_family`] before construction.
    ///
    /// # Safety
    ///
    /// On native platforms the supplied GL context must be current on this thread
    /// during construction, GL operations and drop. The host owns the drawable.
    pub unsafe fn new(
        fonts: fontdb::Database,
        gl: impl Into<Rc<glow::Context>>,
    ) -> io::Result<Self> {
        unsafe { Self::with_font_size(fonts, gl, 16.) }
    }

    /// Like [`Self::new`], with a font size in physical pixels per em.
    ///
    /// # Safety
    ///
    /// The context must satisfy the current-context requirements of [`Self::new`].
    pub unsafe fn with_font_size(
        fonts: fontdb::Database,
        gl: impl Into<Rc<glow::Context>>,
        font_px: f32,
    ) -> io::Result<Self> {
        let fonts = Fonts::new(fonts, font_px)?;
        let gl = gl.into();
        let mut viewport = [0; 4];
        unsafe { gl.get_parameter_i32_slice(glow::VIEWPORT, &mut viewport) };
        let dimension = |n| {
            u16::try_from(n).map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "viewport exceeds Ratatui's size range",
                )
            })
        };
        let pixels = Size::new(dimension(viewport[2])?, dimension(viewport[3])?);
        let renderer = Renderer::new(gl, fonts, pixels)?;
        let grid = Grid::new(renderer.grid_size());
        Ok(Self {
            renderer,
            grid,
            started: web_time::Instant::now(),
        })
    }

    /// Reallocates the retained surface, preserves overlapping cells and queues a repaint.
    /// A zero dimension suspends drawing until a nonempty size is set.
    pub fn resize(&mut self, pixels: impl Into<Size>) -> io::Result<()> {
        let pixels = pixels.into();
        if pixels != self.renderer.pixels {
            self.renderer.resize(pixels)?;
            self.grid.resize(self.renderer.grid_size());
        }
        Ok(())
    }

    /// Returns the physical dimensions of one terminal cell, in pixels.
    pub fn cell_size(&self) -> Size {
        self.renderer.fonts.metrics.cell
    }
}

impl Backend for GlBackend {
    type Error = io::Error;

    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        self.grid.draw(content);
        Ok(())
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        self.grid.show_cursor(false);
        Ok(())
    }
    fn show_cursor(&mut self) -> io::Result<()> {
        self.grid.show_cursor(true);
        Ok(())
    }
    fn get_cursor_position(&mut self) -> io::Result<Position> {
        Ok(self.grid.cursor)
    }
    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
        self.grid.set_cursor(position.into());
        Ok(())
    }
    fn clear(&mut self) -> io::Result<()> {
        self.clear_region(ClearType::All)
    }
    fn clear_region(&mut self, kind: ClearType) -> io::Result<()> {
        self.grid.clear(kind);
        Ok(())
    }
    fn append_lines(&mut self, n: u16) -> io::Result<()> {
        self.grid.append_lines(n);
        Ok(())
    }
    fn scroll_region_up(&mut self, region: Range<u16>, count: u16) -> io::Result<()> {
        self.grid.scroll(region, count, true);
        Ok(())
    }
    fn scroll_region_down(&mut self, region: Range<u16>, count: u16) -> io::Result<()> {
        self.grid.scroll(region, count, false);
        Ok(())
    }
    fn size(&self) -> io::Result<Size> {
        Ok(self.grid.size)
    }
    fn window_size(&mut self) -> io::Result<WindowSize> {
        Ok(WindowSize {
            columns_rows: self.grid.size,
            pixels: self.renderer.pixels,
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        self.grid.advance_blink(self.started.elapsed());
        self.renderer.flush(&self.grid)?;
        self.grid.finish_frame();
        Ok(())
    }
}
