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
//! # unsafe fn draw(gl: std::sync::Arc<glow::Context>, font_bytes: Vec<u8>) -> std::io::Result<()> {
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

use std::{io, marker::PhantomData, ops::Range, sync::Arc};

use glow::HasContext;
use ratatui_core::{
    backend::{Backend, ClearType, WindowSize},
    buffer::Cell,
    layout::{Position, Size},
};

use font::Fonts;
use grid::Grid;
use renderer::Renderer;

/// A Ratatui cell grid with either an attached or separately scheduled renderer.
pub struct BackendWithRenderer<R> {
    renderer: R,
    grid: Grid,
    pixels: Size,
}

/// Renders Ratatui cell updates into a persistent GPU texture on every flush.
pub type GlBackend = BackendWithRenderer<GlRenderer>;

/// A thread-safe Ratatui backend. Its changes accumulate until the host calls
/// [`GlRenderer::render`] on the GL thread.
pub type GridBackend = BackendWithRenderer<()>;

impl GridBackend {
    /// Create a grid for drawing before the window is available.
    pub fn new(columns: u16, rows: u16) -> Self {
        Self {
            renderer: (),
            grid: Grid::new(Size::new(columns, rows)),
            pixels: Size::ZERO,
        }
    }
}

/// Paints a [`GridBackend`] into the current context's default framebuffer.
pub struct GlRenderer {
    // Sharing the glow handle does not make the native context current on another thread.
    _thread_bound: PhantomData<*mut ()>,
    inner: Renderer,
    started: web_time::Instant,
}

impl GlRenderer {
    /// Create a renderer sharing the host's glow handle. Call [`Self::resize`]
    /// to attach a grid and set the physical drawable size before rendering.
    ///
    /// # Safety
    /// The native context must be current on this thread for all GL operations and drop.
    pub unsafe fn new(
        fonts: fontdb::Database,
        gl: Arc<glow::Context>,
        font_px: f32,
    ) -> io::Result<Self> {
        Self::from_handle(fonts, gl, font_px, Size::ZERO)
    }

    fn from_handle(
        fonts: fontdb::Database,
        gl: Arc<glow::Context>,
        font_px: f32,
        pixels: Size,
    ) -> io::Result<Self> {
        Ok(Self {
            _thread_bound: PhantomData,
            inner: Renderer::new(gl, Fonts::new(fonts, font_px)?, pixels)?,
            started: web_time::Instant::now(),
        })
    }

    /// Fit a new or resized grid to the drawable and invalidate its retained contents.
    pub fn resize(&mut self, backend: &mut GridBackend, pixels: Size) -> io::Result<()> {
        self.inner.resize(pixels)?;
        backend.pixels = pixels;
        backend.grid.resize(self.inner.grid_size());
        Ok(())
    }

    /// The shared context on which this renderer's GL objects were created.
    pub fn gl(&self) -> &Arc<glow::Context> {
        &self.inner.gl
    }

    /// Physical dimensions of a cell in the selected font.
    pub fn cell_size(&self) -> Size {
        self.inner.fonts.metrics.cell
    }

    /// Paint pending changes, advance blinking and composite the retained texture.
    pub fn render(&mut self, backend: &mut GridBackend) -> io::Result<()> {
        self.flush_grid(&mut backend.grid)
    }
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
        gl: impl Into<Arc<glow::Context>>,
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
        gl: impl Into<Arc<glow::Context>>,
        font_px: f32,
    ) -> io::Result<Self> {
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
        let renderer = GlRenderer::from_handle(fonts, gl, font_px, pixels)?;
        let grid = Grid::new(renderer.inner.grid_size());
        Ok(Self {
            renderer,
            grid,
            pixels,
        })
    }

    /// Reallocates the retained surface, preserves overlapping cells and queues a repaint.
    /// A zero dimension suspends drawing until a nonempty size is set.
    pub fn resize(&mut self, pixels: impl Into<Size>) -> io::Result<()> {
        let pixels = pixels.into();
        if pixels != self.pixels {
            self.renderer.inner.resize(pixels)?;
            self.pixels = pixels;
            self.grid.resize(self.renderer.inner.grid_size());
        }
        Ok(())
    }

    /// The shared context, suitable for constructing a painter on the same thread.
    pub fn gl(&self) -> &Arc<glow::Context> {
        self.renderer.gl()
    }

    /// Returns the physical dimensions of one terminal cell, in pixels.
    pub fn cell_size(&self) -> Size {
        self.renderer.cell_size()
    }
}

trait FlushGrid {
    fn flush_grid(&mut self, grid: &mut Grid) -> io::Result<()>;
}

impl FlushGrid for () {
    fn flush_grid(&mut self, _: &mut Grid) -> io::Result<()> {
        Ok(())
    }
}

impl FlushGrid for GlRenderer {
    fn flush_grid(&mut self, grid: &mut Grid) -> io::Result<()> {
        grid.advance_blink(self.started.elapsed());
        self.inner.flush(grid)?;
        grid.finish_frame();
        Ok(())
    }
}

impl<R: FlushGrid> Backend for BackendWithRenderer<R> {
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
            pixels: self.pixels,
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        self.renderer.flush_grid(&mut self.grid)
    }
}
