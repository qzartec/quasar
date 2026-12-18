//! Note that this file contains code very similar to [`super::glow_integration`].
//! When making changes to one you often also want to apply it to the other.
//!
//! This is also very complex code, and not very pretty.
//! There is a bunch of improvements we could do,
//! like removing a bunch of `unwraps`.

use std::{cell::RefCell, num::NonZeroU32, rc::Rc, sync::Arc, time::Instant};

use egui_winit::ActionRequested;
use parking_lot::Mutex;
use raw_window_handle::{HasDisplayHandle as _, HasWindowHandle as _};
use winit::{
    event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy},
    window::{Window, WindowId},
};

use ahash::{HashMap, HashSet, HashSetExt};
use egui::{
    DeferredViewportUiCallback, FullOutput, ImmediateViewport, ViewportBuilder, ViewportClass,
    ViewportId, ViewportIdMap, ViewportIdPair, ViewportIdSet, ViewportInfo, ViewportOutput,
};
#[cfg(feature = "accesskit")]
use egui_winit::accesskit_winit;
use winit_integration::UserEvent;

use crate::{
    native::{epi_integration::EpiIntegration, winit_integration::EventResult},
    App, AppCreator, CreationContext, NativeOptions, Result, Storage,
};

use super::{epi_integration, event_loop_context, winit_integration, winit_integration::WinitApp};

// ----------------------------------------------------------------------------
// Types:

pub struct WgpuWinitApp<'app> {
    repaint_proxy: Arc<Mutex<EventLoopProxy<UserEvent>>>,
    app_name: String,
    native_options: NativeOptions,

    /// Set at initialization, then taken and set to `None` in `init_run_state`.
    app_creator: Option<AppCreator<'app>>,

    /// Set when we are actually up and running.
    running: Option<WgpuWinitRunning<'app>>,
}

/// State that is initialized when the application is first starts running via
/// a Resumed event. On Android this ensures that any graphics state is only
/// initialized once the application has an associated `SurfaceView`.
struct WgpuWinitRunning<'app> {
    integration: EpiIntegration,

    /// The users application.
    app: Box<dyn 'app + App>,

    /// Wrapped in an `Rc<RefCell<…>>` so it can be re-entrantly shared via a weak-pointer.
    shared: Rc<RefCell<SharedState>>,
}

/// Everything needed by the immediate viewport renderer.\
///
/// This is shared by all viewports.
///
/// Wrapped in an `Rc<RefCell<…>>` so it can be re-entrantly shared via a weak-pointer.
pub struct SharedState {
    egui_ctx: egui::Context,
    viewports: Viewports,
    painter: NativeWgpuPainter,
    viewport_from_window: HashMap<WindowId, ViewportId>,
    /// Tracks which viewports currently have a live wgpu surface in `painter`.
    /// Guards `on_window_resized` against panicking on uninitialized/torn-down viewports.
    surface_viewports: ViewportIdSet,
    focused_viewport: Option<ViewportId>,
    /// BATAT patch: reused to give every secondary viewport its own AccessKit
    /// adapter. Upstream only attaches one to the root window.
    #[cfg(feature = "accesskit")]
    accesskit_proxy: EventLoopProxy<UserEvent>,
}

pub type Viewports = ViewportIdMap<Viewport>;

pub struct Viewport {
    ids: ViewportIdPair,
    class: ViewportClass,
    builder: ViewportBuilder,
    deferred_commands: Vec<egui::viewport::ViewportCommand>,
    info: ViewportInfo,
    actions_requested: HashSet<ActionRequested>,

    /// `None` for sync viewports.
    viewport_ui_cb: Option<Arc<DeferredViewportUiCallback>>,

    /// Window surface state that's initialized when the app starts running via a Resumed event
    /// and on Android will also be destroyed if the application is paused.
    window: Option<Arc<Window>>,

    /// `window` and `egui_winit` are initialized together.
    egui_winit: Option<egui_winit::State>,
}

// ----------------------------------------------------------------------------

impl<'app> WgpuWinitApp<'app> {
    pub fn new(
        event_loop: &EventLoop<UserEvent>,
        app_name: &str,
        native_options: NativeOptions,
        app_creator: AppCreator<'app>,
    ) -> Self {
        crate::profile_function!();

        #[cfg(feature = "__screenshot")]
        assert!(
            std::env::var("EFRAME_SCREENSHOT_TO").is_err(),
            "EFRAME_SCREENSHOT_TO not yet implemented for wgpu backend"
        );

        Self {
            repaint_proxy: Arc::new(Mutex::new(event_loop.create_proxy())),
            app_name: app_name.to_owned(),
            native_options,
            running: None,
            app_creator: Some(app_creator),
        }
    }

    /// Create a window for all viewports lacking one.
    fn initialized_all_windows(&mut self, event_loop: &ActiveEventLoop) {
        let Some(running) = &mut self.running else {
            return;
        };
        let mut shared = running.shared.borrow_mut();
        let SharedState {
            viewports,
            painter,
            viewport_from_window,
            surface_viewports,
            #[cfg(feature = "accesskit")]
            accesskit_proxy,
            ..
        } = &mut *shared;

        for viewport in viewports.values_mut() {
            viewport.initialize_window(
                event_loop,
                &running.integration.egui_ctx,
                viewport_from_window,
                painter,
                surface_viewports,
                #[cfg(feature = "accesskit")]
                accesskit_proxy,
            );
        }
    }

    #[cfg(target_os = "android")]
    fn recreate_window(&self, event_loop: &ActiveEventLoop, running: &WgpuWinitRunning<'app>) {
        let SharedState {
            egui_ctx,
            viewports,
            viewport_from_window,
            painter,
            surface_viewports,
            ..
        } = &mut *running.shared.borrow_mut();
        #[cfg(feature = "accesskit")]
        let accesskit_proxy = self.repaint_proxy.lock().clone();

        initialize_or_update_viewport(
            viewports,
            ViewportIdPair::ROOT,
            ViewportClass::Root,
            self.native_options.viewport.clone(),
            None,
            painter,
            surface_viewports,
        )
        .initialize_window(
            event_loop,
            egui_ctx,
            viewport_from_window,
            painter,
            surface_viewports,
            #[cfg(feature = "accesskit")]
            &accesskit_proxy,
        );
    }

    #[cfg(target_os = "android")]
    fn drop_window(&mut self) -> Result<(), egui_wgpu::WgpuError> {
        if let Some(running) = &mut self.running {
            let mut shared = running.shared.borrow_mut();
            shared.viewports.remove(&ViewportId::ROOT);
            pollster::block_on(shared.painter.set_window(ViewportId::ROOT, None))?;
        }
        Ok(())
    }

    fn init_run_state(
        &mut self,
        egui_ctx: egui::Context,
        event_loop: &ActiveEventLoop,
        storage: Option<Box<dyn Storage>>,
        window: Window,
        builder: ViewportBuilder,
    ) -> crate::Result<&mut WgpuWinitRunning<'app>> {
        crate::profile_function!();

        let msaa_samples = self.native_options.multisampling.max(1) as _;
        let depth_format = egui_wgpu::depth_format_from_bits(
            self.native_options.depth_buffer,
            self.native_options.stencil_buffer,
        );
        let transparent = self.native_options.viewport.transparent.unwrap_or(false);
        let dithering = self.native_options.dithering;
        #[allow(unsafe_code, unused_mut, unused_unsafe)]
        let mut painter = match &self.native_options.wgpu_setup {
            crate::WgpuSetup::CreateNew => NativeWgpuPainter::CreateNew(
                egui_wgpu::winit::Painter::new(
                    self.native_options.wgpu_options.clone(),
                    msaa_samples,
                    depth_format,
                    transparent,
                    dithering,
                ),
            ),
            crate::WgpuSetup::Existing {
                instance,
                adapter,
                device,
                queue,
            } => NativeWgpuPainter::Existing(ExistingWgpuPainter::new(
                self.native_options.wgpu_options.clone(),
                instance.clone(),
                adapter.clone(),
                device.clone(),
                queue.clone(),
                msaa_samples,
                depth_format,
                transparent,
                dithering,
            )),
        };

        let window = Arc::new(window);

        {
            crate::profile_scope!("set_window");
            pollster::block_on(painter.set_window(ViewportId::ROOT, Some(window.clone())))?;
        }

        let wgpu_render_state = painter.render_state();

        let integration = EpiIntegration::new(
            egui_ctx.clone(),
            &window,
            &self.app_name,
            &self.native_options,
            storage,
            #[cfg(feature = "glow")]
            None,
            #[cfg(feature = "glow")]
            None,
            wgpu_render_state.clone(),
        );

        {
            let event_loop_proxy = self.repaint_proxy.clone();

            egui_ctx.set_request_repaint_callback(move |info| {
                log::trace!("request_repaint_callback: {info:?}");
                let when = Instant::now() + info.delay;
                let cumulative_pass_nr = info.current_cumulative_pass_nr;

                event_loop_proxy
                    .lock()
                    .send_event(UserEvent::RequestRepaint {
                        when,
                        cumulative_pass_nr,
                        viewport_id: info.viewport_id,
                    })
                    .ok();
            });
        }

        #[allow(unused_mut)] // used for accesskit
        let mut egui_winit = egui_winit::State::new(
            egui_ctx.clone(),
            ViewportId::ROOT,
            event_loop,
            Some(window.scale_factor() as f32),
            event_loop.system_theme(),
            painter.max_texture_side(),
        );

        #[cfg(feature = "accesskit")]
        {
            let event_loop_proxy = self.repaint_proxy.lock().clone();
            egui_winit.init_accesskit(&window, event_loop_proxy);
        }

        let app_creator = std::mem::take(&mut self.app_creator)
            .expect("Single-use AppCreator has unexpectedly already been taken");
        let cc = CreationContext {
            egui_ctx: egui_ctx.clone(),
            integration_info: integration.frame.info().clone(),
            storage: integration.frame.storage(),
            #[cfg(feature = "glow")]
            gl: None,
            #[cfg(feature = "glow")]
            get_proc_address: None,
            wgpu_render_state,
            raw_display_handle: window.display_handle().map(|h| h.as_raw()),
            raw_window_handle: window.window_handle().map(|h| h.as_raw()),
        };
        let app = {
            crate::profile_scope!("user_app_creator");
            app_creator(&cc).map_err(crate::Error::AppCreation)?
        };

        let mut viewport_from_window = HashMap::default();
        viewport_from_window.insert(window.id(), ViewportId::ROOT);

        let mut info = ViewportInfo::default();
        egui_winit::update_viewport_info(&mut info, &egui_ctx, &window, true);

        let mut viewports = Viewports::default();
        viewports.insert(
            ViewportId::ROOT,
            Viewport {
                ids: ViewportIdPair::ROOT,
                class: ViewportClass::Root,
                builder,
                deferred_commands: vec![],
                info,
                actions_requested: Default::default(),
                viewport_ui_cb: None,
                window: Some(window),
                egui_winit: Some(egui_winit),
            },
        );

        let mut surface_viewports = ViewportIdSet::default();
        surface_viewports.insert(ViewportId::ROOT);
        let shared = Rc::new(RefCell::new(SharedState {
            egui_ctx,
            viewport_from_window,
            viewports,
            painter,
            surface_viewports,
            focused_viewport: Some(ViewportId::ROOT),
            #[cfg(feature = "accesskit")]
            accesskit_proxy: self.repaint_proxy.lock().clone(),
        }));

        {
            // Create a weak pointer so that we don't keep state alive for too long.
            let shared = Rc::downgrade(&shared);
            let beginning = integration.beginning;

            egui::Context::set_immediate_viewport_renderer(move |_egui_ctx, immediate_viewport| {
                if let Some(shared) = shared.upgrade() {
                    render_immediate_viewport(beginning, &shared, immediate_viewport);
                } else {
                    log::warn!("render_sync_callback called after window closed");
                }
            });
        }

        Ok(self.running.insert(WgpuWinitRunning {
            integration,
            app,
            shared,
        }))
    }
}

impl<'app> WinitApp for WgpuWinitApp<'app> {
    fn egui_ctx(&self) -> Option<&egui::Context> {
        self.running.as_ref().map(|r| &r.integration.egui_ctx)
    }

    fn window(&self, window_id: WindowId) -> Option<Arc<Window>> {
        self.running
            .as_ref()
            .and_then(|r| {
                let shared = r.shared.borrow();
                shared
                    .viewport_from_window
                    .get(&window_id)
                    .and_then(|id| shared.viewports.get(id).map(|v| v.window.clone()))
            })
            .flatten()
    }

    fn window_id_from_viewport_id(&self, id: ViewportId) -> Option<WindowId> {
        let running = self.running.as_ref()?;
        let shared = running.shared.borrow();
        let mut current = id;
        for _ in 0..16 {
            let Some(viewport) = shared.viewports.get(&current) else {
                break;
            };
            if current == ViewportId::ROOT || viewport.viewport_ui_cb.is_some() {
                break;
            }
            current = viewport.ids.parent;
        }
        Some(shared.viewports.get(&current)?.window.as_ref()?.id())
    }

    fn save_and_destroy(&mut self) {
        if let Some(mut running) = self.running.take() {
            running.save_and_destroy();
        }
    }

    fn run_ui_and_paint(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
    ) -> Result<EventResult> {
        self.initialized_all_windows(event_loop);

        if let Some(running) = &mut self.running {
            running.run_ui_and_paint(window_id)
        } else {
            Ok(EventResult::Wait)
        }
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) -> crate::Result<EventResult> {
        log::debug!("Event::Resumed");

        let running = if let Some(running) = &self.running {
            #[cfg(target_os = "android")]
            self.recreate_window(event_loop, running);
            running
        } else {
            let storage = if let Some(file) = &self.native_options.persistence_path {
                epi_integration::create_storage_with_file(file)
            } else {
                epi_integration::create_storage(
                    self.native_options
                        .viewport
                        .app_id
                        .as_ref()
                        .unwrap_or(&self.app_name),
                )
            };
            let egui_ctx = winit_integration::create_egui_context(storage.as_deref());
            let (window, builder) = create_window(
                &egui_ctx,
                event_loop,
                storage.as_deref(),
                &mut self.native_options,
            )?;
            self.init_run_state(egui_ctx, event_loop, storage, window, builder)?
        };

        let viewport = &running.shared.borrow().viewports[&ViewportId::ROOT];
        if let Some(window) = &viewport.window {
            Ok(EventResult::RepaintNow(window.id()))
        } else {
            Ok(EventResult::Wait)
        }
    }

    fn suspended(&mut self, _: &ActiveEventLoop) -> crate::Result<EventResult> {
        #[cfg(target_os = "android")]
        self.drop_window()?;
        Ok(EventResult::Wait)
    }

    fn device_event(
        &mut self,
        _: &ActiveEventLoop,
        _: winit::event::DeviceId,
        event: winit::event::DeviceEvent,
    ) -> crate::Result<EventResult> {
        if let winit::event::DeviceEvent::MouseMotion { delta } = event {
            if let Some(running) = &mut self.running {
                let mut shared = running.shared.borrow_mut();
                if let Some(viewport) = shared
                    .focused_viewport
                    .and_then(|viewport| shared.viewports.get_mut(&viewport))
                {
                    if let Some(egui_winit) = viewport.egui_winit.as_mut() {
                        egui_winit.on_mouse_motion(delta);
                    }

                    if let Some(window) = viewport.window.as_ref() {
                        return Ok(EventResult::RepaintNext(window.id()));
                    }
                }
            }
        }

        Ok(EventResult::Wait)
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: winit::event::WindowEvent,
    ) -> crate::Result<EventResult> {
        self.initialized_all_windows(event_loop);

        if let Some(running) = &mut self.running {
            Ok(running.on_window_event(window_id, &event))
        } else {
            Ok(EventResult::Wait)
        }
    }

    #[cfg(feature = "accesskit")]
    fn on_accesskit_event(&mut self, event: accesskit_winit::Event) -> crate::Result<EventResult> {
        if let Some(running) = &mut self.running {
            let mut shared_lock = running.shared.borrow_mut();
            let SharedState {
                viewport_from_window,
                viewports,
                ..
            } = &mut *shared_lock;
            if let Some(viewport) = viewport_from_window
                .get(&event.window_id)
                .and_then(|id| viewports.get_mut(id))
            {
                if let Some(egui_winit) = &mut viewport.egui_winit {
                    return Ok(winit_integration::on_accesskit_window_event(
                        egui_winit,
                        event.window_id,
                        &event.window_event,
                    ));
                }
            }
        }

        Ok(EventResult::Wait)
    }
}

impl<'app> WgpuWinitRunning<'app> {
    fn save_and_destroy(&mut self) {
        crate::profile_function!();

        let mut shared = self.shared.borrow_mut();
        if let Some(Viewport { window, .. }) = shared.viewports.get(&ViewportId::ROOT) {
            self.integration.save(self.app.as_mut(), window.as_deref());
        }

        #[cfg(feature = "glow")]
        self.app.on_exit(None);

        #[cfg(not(feature = "glow"))]
        self.app.on_exit();

        shared.painter.destroy();
    }

    /// This is called both for the root viewport, and all deferred viewports
    fn run_ui_and_paint(&mut self, window_id: WindowId) -> Result<EventResult> {
        crate::profile_function!();

        let Some(viewport_id) = self
            .shared
            .borrow()
            .viewport_from_window
            .get(&window_id)
            .copied()
        else {
            return Ok(EventResult::Wait);
        };

        #[cfg(feature = "puffin")]
        puffin::GlobalProfiler::lock().new_frame();

        let Self {
            app,
            integration,
            shared,
        } = self;

        let mut frame_timer = crate::stopwatch::Stopwatch::new();
        frame_timer.start();

        let (viewport_ui_cb, raw_input) = {
            crate::profile_scope!("Prepare");
            let mut shared_lock = shared.borrow_mut();

            let SharedState {
                viewports,
                painter,
                surface_viewports,
                ..
            } = &mut *shared_lock;

            if viewport_id != ViewportId::ROOT {
                let Some(viewport) = viewports.get(&viewport_id) else {
                    return Ok(EventResult::Wait);
                };

                if viewport.viewport_ui_cb.is_none() {
                    // This will only happen if this is an immediate viewport.
                    // That means that the viewport cannot be rendered by itself and needs his parent to be rendered.
                    if let Some(viewport) = viewports.get(&viewport.ids.parent) {
                        if let Some(window) = viewport.window.as_ref() {
                            return Ok(EventResult::RepaintNext(window.id()));
                        }
                    }
                    return Ok(EventResult::Wait);
                }
            }

            let Some(viewport) = viewports.get_mut(&viewport_id) else {
                return Ok(EventResult::Wait);
            };

            let Viewport {
                viewport_ui_cb,
                window,
                egui_winit,
                info,
                ..
            } = viewport;

            let viewport_ui_cb = viewport_ui_cb.clone();

            let Some(window) = window else {
                return Ok(EventResult::Wait);
            };
            egui_winit::update_viewport_info(info, &integration.egui_ctx, window, false);

            {
                crate::profile_scope!("set_window");
                if let Err(error) =
                    pollster::block_on(painter.set_window(viewport_id, Some(window.clone())))
                {
                    if viewport_id == ViewportId::ROOT {
                        return Err(error.into());
                    }
                    report_viewport_error(&integration.egui_ctx, viewport_id, &error);
                    return Ok(EventResult::Wait);
                }
                surface_viewports.insert(viewport_id);
            }

            let Some(egui_winit) = egui_winit.as_mut() else {
                return Ok(EventResult::Wait);
            };
            let mut raw_input = egui_winit.take_egui_input(window);

            integration.pre_update();

            raw_input.time = Some(integration.beginning.elapsed().as_secs_f64());
            raw_input.viewports = viewports
                .iter()
                .map(|(id, viewport)| (*id, viewport.info.clone()))
                .collect();

            (viewport_ui_cb, raw_input)
        };

        // ------------------------------------------------------------

        // Runs the update, which could call immediate viewports,
        // so make sure we hold no locks here!
        let full_output = integration.update(app.as_mut(), viewport_ui_cb.as_deref(), raw_input);

        // ------------------------------------------------------------

        let mut dead_viewports = Vec::new();
        let exit = {
            let mut shared_mut = shared.borrow_mut();

            let SharedState {
                egui_ctx,
                viewports,
                painter,
                viewport_from_window,
                surface_viewports,
                ..
            } = &mut *shared_mut;

            let FullOutput {
                platform_output,
                textures_delta,
                shapes,
                pixels_per_point,
                viewport_output,
            } = full_output;

            dead_viewports.extend(remove_viewports_not_in(
                egui_ctx,
                viewports,
                painter,
                viewport_from_window,
                surface_viewports,
                &viewport_output,
            ));

            let Some(viewport) = viewports.get_mut(&viewport_id) else {
                drop(shared_mut);
                drop(dead_viewports);
                return Ok(EventResult::Wait);
            };

            viewport.info.events.clear(); // they should have been processed

            let Viewport {
                window: Some(window),
                egui_winit: Some(egui_winit),
                ..
            } = viewport
            else {
                drop(shared_mut);
                drop(dead_viewports);
                return Ok(EventResult::Wait);
            };

            egui_winit.handle_platform_output(window, platform_output);

            let clipped_primitives = egui_ctx.tessellate(shapes, pixels_per_point);

            let screenshot_requested = viewport
                .actions_requested
                .take(&ActionRequested::Screenshot)
                .is_some();
            let (vsync_secs, screenshot) = painter.paint_and_update_textures(
                viewport_id,
                pixels_per_point,
                app.clear_color(&egui_ctx.style().visuals),
                &clipped_primitives,
                &textures_delta,
                screenshot_requested,
            );
            let mut had_follow_up_action = false;
            if let Some(screenshot) = screenshot {
                egui_winit
                    .egui_input_mut()
                    .events
                    .push(egui::Event::Screenshot {
                        viewport_id,
                        image: screenshot.into(),
                    });
                had_follow_up_action = true;
            }

            for action in viewport.actions_requested.drain() {
                match action {
                    ActionRequested::Screenshot => {
                        // already handled above
                    }
                    ActionRequested::Cut => {
                        egui_winit.egui_input_mut().events.push(egui::Event::Cut);
                        had_follow_up_action = true;
                    }
                    ActionRequested::Copy => {
                        egui_winit.egui_input_mut().events.push(egui::Event::Copy);
                        had_follow_up_action = true;
                    }
                    ActionRequested::Paste => {
                        egui_winit.push_paste_event();
                        had_follow_up_action = true;
                    }
                }
            }
            if had_follow_up_action {
                egui_ctx.request_repaint_of(viewport_id);
            }

            integration.post_rendering(window);

            dead_viewports.extend(handle_viewport_output(
                &integration.egui_ctx,
                &viewport_output,
                viewports,
                painter,
                viewport_from_window,
                surface_viewports,
            ));

            let window = viewport_from_window
                .get(&window_id)
                .and_then(|id| viewports.get(id))
                .and_then(|vp| vp.window.as_ref());

            integration.report_frame_time(frame_timer.total_time_sec() - vsync_secs); // don't count auto-save time as part of regular frame time

            integration.maybe_autosave(app.as_mut(), window.map(|w| w.as_ref()));

            if let Some(window) = window {
                if window.is_minimized() == Some(true) {
                    // On Mac, a minimized Window uses up all CPU:
                    // https://github.com/emilk/egui/issues/325
                    crate::profile_scope!("minimized_sleep");
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }

            integration.should_close()
        };
        // Destroy closed native windows only after releasing `shared.borrow_mut()`
        // and after `painter.gc_viewports` has already destroyed their DXGI surfaces.
        drop(dead_viewports);

        if exit {
            Ok(EventResult::Exit)
        } else {
            Ok(EventResult::Wait)
        }
    }

    fn on_window_event(
        &mut self,
        window_id: WindowId,
        event: &winit::event::WindowEvent,
    ) -> EventResult {
        let Self {
            integration,
            shared,
            ..
        } = self;
        let mut shared = shared.borrow_mut();

        let viewport_id = shared.viewport_from_window.get(&window_id).copied();

        // On Windows, if a window is resized by the user, it should repaint synchronously, inside the
        // event handler.
        //
        // If this is not done, the compositor will assume that the window does not want to redraw,
        // and continue ahead.
        //
        // In eframe's case, that causes the window to rapidly flicker, as it struggles to deliver
        // new frames to the compositor in time.
        //
        // The flickering is technically glutin or glow's fault, but we should be responding properly
        // to resizes anyway, as doing so avoids dropping frames.
        //
        // See: https://github.com/emilk/egui/issues/903
        let mut repaint_asap = false;

        match event {
            winit::event::WindowEvent::Focused(new_focused) => {
                shared.focused_viewport = new_focused.then(|| viewport_id).flatten();
            }

            winit::event::WindowEvent::Resized(physical_size) => {
                // Resize with 0 width and height is used by winit to signal a minimize event on Windows.
                // See: https://github.com/rust-windowing/winit/issues/208
                // This solves an issue where the app would panic when minimizing on Windows.
                if let Some(viewport_id) = viewport_id {
                    if let (Some(width), Some(height)) = (
                        NonZeroU32::new(physical_size.width),
                        NonZeroU32::new(physical_size.height),
                    ) {
                        repaint_asap = true;
                        if shared.surface_viewports.contains(&viewport_id) {
                            shared.painter.on_window_resized(viewport_id, width, height);
                        }
                    }
                }
            }

            winit::event::WindowEvent::CloseRequested => {
                if viewport_id == Some(ViewportId::ROOT) && integration.should_close() {
                    log::debug!(
                        "Received WindowEvent::CloseRequested for main viewport - shutting down."
                    );
                    return EventResult::Exit;
                }

                log::debug!("Received WindowEvent::CloseRequested for viewport {viewport_id:?}");

                if let Some(viewport_id) = viewport_id {
                    if let Some(viewport) = shared.viewports.get_mut(&viewport_id) {
                        // Tell viewport it should close:
                        viewport.info.events.push(egui::ViewportEvent::Close);

                        // We may need to repaint both us and our parent to close the window,
                        // and perhaps twice (once to notice the close-event, once again to enforce it).
                        // `request_repaint_of` does a double-repaint though:
                        integration.egui_ctx.request_repaint_of(viewport_id);
                        integration.egui_ctx.request_repaint_of(viewport.ids.parent);
                    }
                }
            }

            _ => {}
        };

        let event_response = viewport_id
            .and_then(|viewport_id| {
                shared.viewports.get_mut(&viewport_id).and_then(|viewport| {
                    Some(integration.on_window_event(
                        viewport.window.as_deref()?,
                        viewport.egui_winit.as_mut()?,
                        event,
                    ))
                })
            })
            .unwrap_or_default();

        if integration.should_close() {
            EventResult::Exit
        } else if event_response.repaint {
            if repaint_asap {
                EventResult::RepaintNow(window_id)
            } else {
                EventResult::RepaintNext(window_id)
            }
        } else {
            EventResult::Wait
        }
    }
}

fn report_viewport_error(ctx: &egui::Context, id: ViewportId, error: &dyn std::fmt::Display) {
    log::error!("Could not initialize viewport {id:?}: {error}");
    if id != ViewportId::ROOT {
        ctx.data_mut(|data| {
            data.insert_temp(
                egui::Id::new(("qzartec-native-viewport-error", id)),
                error.to_string(),
            );
        });
        ctx.request_repaint_of(ViewportId::ROOT);
    }
}

impl Viewport {
    /// Create winit window, if needed.
    fn initialize_window(
        &mut self,
        event_loop: &ActiveEventLoop,
        egui_ctx: &egui::Context,
        windows_id: &mut HashMap<WindowId, ViewportId>,
        painter: &mut NativeWgpuPainter,
        surface_viewports: &mut ViewportIdSet,
        #[cfg(feature = "accesskit")] accesskit_proxy: &EventLoopProxy<UserEvent>,
    ) {
        if self.window.is_some() {
            return; // we already have one
        }

        crate::profile_function!();

        let viewport_id = self.ids.this;

        match egui_winit::create_window(egui_ctx, event_loop, &self.builder) {
            Ok(window) => {
                windows_id.insert(window.id(), viewport_id);
                // BATAT uses the native HWND to own dialogs and file pickers.
                #[cfg(target_os = "windows")]
                if let Ok(handle) = window.window_handle() {
                    if let raw_window_handle::RawWindowHandle::Win32(handle) = handle.as_raw() {
                        egui_ctx.data_mut(|data| {
                            data.insert_temp(
                                egui::Id::new(("qzartec-native-viewport-hwnd", viewport_id)),
                                handle.hwnd.get(),
                            );
                        });
                    }
                }

                let window = Arc::new(window);

                if let Err(err) =
                    pollster::block_on(painter.set_window(viewport_id, Some(window.clone())))
                {
                    report_viewport_error(egui_ctx, viewport_id, &err);
                    windows_id.remove(&window.id());
                    return;
                }
                surface_viewports.insert(viewport_id);

                self.egui_winit = Some(egui_winit::State::new(
                    egui_ctx.clone(),
                    viewport_id,
                    event_loop,
                    Some(window.scale_factor() as f32),
                    event_loop.system_theme(),
                    painter.max_texture_side(),
                ));

                // BATAT patch: every native tool window publishes its own
                // AccessKit tree. Upstream only attaches an adapter to the root
                // window, so Windows UI Automation (and therefore Narrator)
                // could not read controls inside secondary viewports.
                #[cfg(feature = "accesskit")]
                if let Some(egui_winit) = self.egui_winit.as_mut() {
                    egui_winit.init_accesskit(&window, accesskit_proxy.clone());
                }

                egui_winit::update_viewport_info(&mut self.info, egui_ctx, &window, true);
                self.window = Some(window);
            }
            Err(err) => {
                report_viewport_error(egui_ctx, viewport_id, &err);
            }
        }
    }
}

fn create_window(
    egui_ctx: &egui::Context,
    event_loop: &ActiveEventLoop,
    storage: Option<&dyn Storage>,
    native_options: &mut NativeOptions,
) -> Result<(Window, ViewportBuilder), winit::error::OsError> {
    crate::profile_function!();

    let window_settings = epi_integration::load_window_settings(storage);
    let viewport_builder = epi_integration::viewport_builder(
        egui_ctx.zoom_factor(),
        event_loop,
        native_options,
        window_settings,
    )
    .with_visible(false); // Start hidden until we render the first frame to fix white flash on startup (https://github.com/emilk/egui/pull/3631)

    let window = egui_winit::create_window(egui_ctx, event_loop, &viewport_builder)?;
    epi_integration::apply_window_settings(&window, window_settings);
    Ok((window, viewport_builder))
}

fn render_immediate_viewport(
    beginning: Instant,
    shared: &RefCell<SharedState>,
    immediate_viewport: ImmediateViewport<'_>,
) {
    crate::profile_function!();

    let ImmediateViewport {
        ids,
        builder,
        mut viewport_ui_cb,
    } = immediate_viewport;

    let input = {
        let SharedState {
            egui_ctx,
            viewports,
            painter,
            viewport_from_window,
            surface_viewports,
            #[cfg(feature = "accesskit")]
            accesskit_proxy,
            ..
        } = &mut *shared.borrow_mut();

        let viewport = initialize_or_update_viewport(
            viewports,
            ids,
            ViewportClass::Immediate,
            builder,
            None,
            painter,
            surface_viewports,
        );
        if viewport.window.is_none() {
            let accesskit_proxy = accesskit_proxy.clone();
            event_loop_context::with_current_event_loop(|event_loop| {
                viewport.initialize_window(
                    event_loop,
                    egui_ctx,
                    viewport_from_window,
                    painter,
                    surface_viewports,
                    #[cfg(feature = "accesskit")]
                    &accesskit_proxy,
                );
            });
        }

        let (Some(window), Some(egui_winit)) = (&viewport.window, &mut viewport.egui_winit) else {
            return;
        };
        egui_winit::update_viewport_info(&mut viewport.info, egui_ctx, window, false);

        let mut input = egui_winit.take_egui_input(window);
        input.viewports = viewports
            .iter()
            .map(|(id, viewport)| (*id, viewport.info.clone()))
            .collect();
        input.time = Some(beginning.elapsed().as_secs_f64());
        input
    };

    let egui_ctx = shared.borrow().egui_ctx.clone();

    // ------------------------------------------

    // Run the user code, which could re-entrantly call this function again (!).
    // Make sure no locks are held during this call.
    let egui::FullOutput {
        platform_output,
        textures_delta,
        shapes,
        pixels_per_point,
        viewport_output,
    } = egui_ctx.run(input, |ctx| {
        viewport_ui_cb(ctx);
    });

    // ------------------------------------------

    let dead_viewports = {
        let mut shared_mut = shared.borrow_mut();
        let SharedState {
            viewports,
            painter,
            viewport_from_window,
            surface_viewports,
            ..
        } = &mut *shared_mut;

        let Some(viewport) = viewports.get_mut(&ids.this) else {
            return;
        };
        viewport.info.events.clear(); // they should have been processed
        let (Some(egui_winit), Some(window)) = (&mut viewport.egui_winit, &viewport.window) else {
            return;
        };

        {
            crate::profile_scope!("set_window");
            if let Err(err) =
                pollster::block_on(painter.set_window(ids.this, Some(window.clone())))
            {
                report_viewport_error(&egui_ctx, ids.this, &err);
                return;
            }
            surface_viewports.insert(ids.this);
        }

        let clipped_primitives = egui_ctx.tessellate(shapes, pixels_per_point);
        let screenshot_requested = viewport
            .actions_requested
            .take(&ActionRequested::Screenshot)
            .is_some();
        let (_, screenshot) = painter.paint_and_update_textures(
            ids.this,
            pixels_per_point,
            [0.0, 0.0, 0.0, 0.0],
            &clipped_primitives,
            &textures_delta,
            screenshot_requested,
        );
        let mut had_follow_up_action = false;
        if let Some(screenshot) = screenshot {
            egui_winit
                .egui_input_mut()
                .events
                .push(egui::Event::Screenshot {
                    viewport_id: ids.this,
                    image: screenshot.into(),
                });
            had_follow_up_action = true;
        }

        for action in viewport.actions_requested.drain() {
            match action {
                ActionRequested::Screenshot => {}
                ActionRequested::Cut => {
                    egui_winit.egui_input_mut().events.push(egui::Event::Cut);
                    had_follow_up_action = true;
                }
                ActionRequested::Copy => {
                    egui_winit.egui_input_mut().events.push(egui::Event::Copy);
                    had_follow_up_action = true;
                }
                ActionRequested::Paste => {
                    egui_winit.push_paste_event();
                    had_follow_up_action = true;
                }
            }
        }
        if had_follow_up_action {
            egui_ctx.request_repaint_of(ids.this);
        }

        egui_winit.handle_platform_output(window, platform_output);

        handle_viewport_output(
            &egui_ctx,
            &viewport_output,
            viewports,
            painter,
            viewport_from_window,
            surface_viewports,
        )
    };
    drop(dead_viewports);
}

pub(crate) fn remove_viewports_not_in(
    _egui_ctx: &egui::Context,
    viewports: &mut ViewportIdMap<Viewport>,
    painter: &mut NativeWgpuPainter,
    viewport_from_window: &mut HashMap<WindowId, ViewportId>,
    surface_viewports: &mut ViewportIdSet,
    viewport_output: &ViewportIdMap<ViewportOutput>,
) -> Vec<Viewport> {
    let active_viewports_ids: ViewportIdSet = viewport_output.keys().copied().collect();

    // Destroy wgpu/DXGI surfaces BEFORE dropping the underlying native windows.
    painter.gc_viewports(&active_viewports_ids);
    surface_viewports.retain(|id| active_viewports_ids.contains(id));

    // Prune dead viewports:
    let dead_ids: Vec<ViewportId> = viewports
        .keys()
        .copied()
        .filter(|id| !active_viewports_ids.contains(id))
        .collect();
    let mut removed = Vec::with_capacity(dead_ids.len());
    for id in dead_ids {
        #[cfg(target_os = "windows")]
        _egui_ctx.data_mut(|data| {
            data.remove::<isize>(egui::Id::new(("qzartec-native-viewport-hwnd", id)));
        });
        if let Some(viewport) = viewports.remove(&id) {
            removed.push(viewport);
        }
    }
    viewport_from_window.retain(|_, id| active_viewports_ids.contains(id));
    removed
}

/// Add new viewports, and update existing ones:
fn handle_viewport_output(
    egui_ctx: &egui::Context,
    viewport_output: &ViewportIdMap<ViewportOutput>,
    viewports: &mut ViewportIdMap<Viewport>,
    painter: &mut NativeWgpuPainter,
    viewport_from_window: &mut HashMap<WindowId, ViewportId>,
    surface_viewports: &mut ViewportIdSet,
) -> Vec<Viewport> {
    for (
        viewport_id,
        ViewportOutput {
            parent,
            class,
            builder,
            viewport_ui_cb,
            mut commands,
            repaint_delay: _, // ignored - we listened to the repaint callback instead
        },
    ) in viewport_output.clone()
    {
        let ids = ViewportIdPair::from_self_and_parent(viewport_id, parent);

        let viewport = initialize_or_update_viewport(
            viewports,
            ids,
            class,
            builder,
            viewport_ui_cb,
            painter,
            surface_viewports,
        );

        if let Some(window) = viewport.window.as_ref() {
            let old_inner_size = window.inner_size();

            viewport.deferred_commands.append(&mut commands);

            egui_winit::process_viewport_commands(
                egui_ctx,
                &mut viewport.info,
                std::mem::take(&mut viewport.deferred_commands),
                window,
                &mut viewport.actions_requested,
            );
            #[cfg(windows)]
            if let Some(state) = &mut viewport.egui_winit {
                state.process_rdp_cursor_capture(window);
            }

            // For Wayland : https://github.com/emilk/egui/issues/4196
            if cfg!(target_os = "linux") {
                let new_inner_size = window.inner_size();
                if new_inner_size != old_inner_size {
                    if let (Some(width), Some(height)) = (
                        NonZeroU32::new(new_inner_size.width),
                        NonZeroU32::new(new_inner_size.height),
                    ) {
                        if surface_viewports.contains(&viewport_id) {
                            painter.on_window_resized(viewport_id, width, height);
                        }
                    }
                }
            }
        }
    }

    remove_viewports_not_in(
        egui_ctx,
        viewports,
        painter,
        viewport_from_window,
        surface_viewports,
        viewport_output,
    )
}

fn initialize_or_update_viewport<'a>(
    viewports: &'a mut Viewports,
    ids: ViewportIdPair,
    class: ViewportClass,
    mut builder: ViewportBuilder,
    viewport_ui_cb: Option<Arc<dyn Fn(&egui::Context) + Send + Sync>>,
    painter: &mut NativeWgpuPainter,
    surface_viewports: &mut ViewportIdSet,
) -> &'a mut Viewport {
    crate::profile_function!();

    if builder.icon.is_none() {
        // Inherit icon from parent
        builder.icon = viewports
            .get_mut(&ids.parent)
            .and_then(|vp| vp.builder.icon.clone());
    }

    match viewports.entry(ids.this) {
        std::collections::hash_map::Entry::Vacant(entry) => {
            // New viewport:
            log::debug!("Creating new viewport {:?} ({:?})", ids.this, builder.title);
            entry.insert(Viewport {
                ids,
                class,
                builder,
                deferred_commands: vec![],
                info: Default::default(),
                actions_requested: HashSet::new(),
                viewport_ui_cb,
                window: None,
                egui_winit: None,
            })
        }

        std::collections::hash_map::Entry::Occupied(mut entry) => {
            // Patch an existing viewport:
            let viewport = entry.get_mut();

            viewport.class = class;
            viewport.ids.parent = ids.parent;
            viewport.viewport_ui_cb = viewport_ui_cb;

            let (mut delta_commands, recreate) = viewport.builder.patch(builder);

            if recreate {
                log::debug!(
                    "Recreating window for viewport {:?} ({:?})",
                    ids.this,
                    viewport.builder.title
                );
                // Destroy the wgpu/DXGI surface BEFORE dropping the native window.
                surface_viewports.remove(&viewport.ids.this);
                if let Err(err) = pollster::block_on(painter.set_window(viewport.ids.this, None)) {
                    log::error!(
                        "when rendering viewport_id={:?}, set_window Error {err}",
                        viewport.ids.this
                    );
                }
                viewport.egui_winit = None;
                viewport.window = None;
            }

            viewport.deferred_commands.append(&mut delta_commands);

            entry.into_mut()
        }
    }
}

pub enum NativeWgpuPainter {
    CreateNew(egui_wgpu::winit::Painter),
    Existing(ExistingWgpuPainter),
}

impl NativeWgpuPainter {
    pub fn render_state(&self) -> Option<egui_wgpu::RenderState> {
        match self {
            Self::CreateNew(painter) => painter.render_state(),
            Self::Existing(painter) => painter.render_state(),
        }
    }

    pub async fn set_window(
        &mut self,
        viewport_id: ViewportId,
        window: Option<Arc<Window>>,
    ) -> std::result::Result<(), egui_wgpu::WgpuError> {
        match self {
            Self::CreateNew(painter) => painter.set_window(viewport_id, window).await,
            Self::Existing(painter) => painter.set_window(viewport_id, window),
        }
    }

    pub fn max_texture_side(&self) -> Option<usize> {
        match self {
            Self::CreateNew(painter) => painter.max_texture_side(),
            Self::Existing(painter) => painter.max_texture_side(),
        }
    }

    pub fn on_window_resized(
        &mut self,
        viewport_id: ViewportId,
        width_in_pixels: NonZeroU32,
        height_in_pixels: NonZeroU32,
    ) {
        match self {
            Self::CreateNew(painter) => {
                painter.on_window_resized(viewport_id, width_in_pixels, height_in_pixels);
            }
            Self::Existing(painter) => {
                painter.on_window_resized(viewport_id, width_in_pixels, height_in_pixels);
            }
        }
    }

    pub fn paint_and_update_textures(
        &mut self,
        viewport_id: ViewportId,
        pixels_per_point: f32,
        clear_color: [f32; 4],
        clipped_primitives: &[egui::ClippedPrimitive],
        textures_delta: &egui::TexturesDelta,
        capture: bool,
    ) -> (f32, Option<egui::ColorImage>) {
        match self {
            Self::CreateNew(painter) => painter.paint_and_update_textures(
                viewport_id,
                pixels_per_point,
                clear_color,
                clipped_primitives,
                textures_delta,
                capture,
            ),
            Self::Existing(painter) => painter.paint_and_update_textures(
                viewport_id,
                pixels_per_point,
                clear_color,
                clipped_primitives,
                textures_delta,
                capture,
            ),
        }
    }

    pub fn gc_viewports(&mut self, active_viewports: &ViewportIdSet) {
        match self {
            Self::CreateNew(painter) => painter.gc_viewports(active_viewports),
            Self::Existing(painter) => painter.gc_viewports(active_viewports),
        }
    }

    pub fn destroy(&mut self) {
        match self {
            Self::CreateNew(painter) => painter.destroy(),
            Self::Existing(painter) => painter.destroy(),
        }
    }
}

struct ExistingSurfaceState {
    surface: wgpu::Surface<'static>,
    alpha_mode: wgpu::CompositeAlphaMode,
    width: u32,
    height: u32,
    supports_screenshot: bool,
}

struct ExistingCaptureState {
    texture: wgpu::Texture,
    buffer: wgpu::Buffer,
    unpadded_bytes_per_row: u32,
    padded_bytes_per_row: u32,
}

impl ExistingCaptureState {
    fn new(device: &Arc<wgpu::Device>, surface_texture: &wgpu::Texture) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("egui_screen_capture_texture"),
            size: surface_texture.size(),
            mip_level_count: surface_texture.mip_level_count(),
            sample_count: surface_texture.sample_count(),
            dimension: surface_texture.dimension(),
            format: surface_texture.format(),
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });

        let unpadded_bytes_per_row = surface_texture.width() * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bytes_per_row = unpadded_bytes_per_row.div_ceil(align) * align;

        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("egui_screen_capture_buffer"),
            size: u64::from(padded_bytes_per_row) * u64::from(texture.height()),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        Self {
            texture,
            buffer,
            unpadded_bytes_per_row,
            padded_bytes_per_row,
        }
    }
}

pub struct ExistingWgpuPainter {
    configuration: egui_wgpu::WgpuConfiguration,
    instance: Arc<wgpu::Instance>,
    adapter: Arc<wgpu::Adapter>,
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    msaa_samples: u32,
    support_transparent_backbuffer: bool,
    dithering: bool,
    depth_format: Option<wgpu::TextureFormat>,
    screen_capture_state: Option<ExistingCaptureState>,
    render_state: Option<egui_wgpu::RenderState>,
    depth_texture_view: ViewportIdMap<wgpu::TextureView>,
    msaa_texture_view: ViewportIdMap<wgpu::TextureView>,
    surfaces: ViewportIdMap<ExistingSurfaceState>,
}

impl ExistingWgpuPainter {
    #[allow(clippy::too_many_arguments)]
    fn new(
        configuration: egui_wgpu::WgpuConfiguration,
        instance: Arc<wgpu::Instance>,
        adapter: Arc<wgpu::Adapter>,
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        msaa_samples: u32,
        depth_format: Option<wgpu::TextureFormat>,
        support_transparent_backbuffer: bool,
        dithering: bool,
    ) -> Self {
        Self {
            configuration,
            instance,
            adapter,
            device,
            queue,
            msaa_samples,
            support_transparent_backbuffer,
            dithering,
            depth_format,
            screen_capture_state: None,
            render_state: None,
            depth_texture_view: Default::default(),
            msaa_texture_view: Default::default(),
            surfaces: Default::default(),
        }
    }

    fn render_state(&self) -> Option<egui_wgpu::RenderState> {
        self.render_state.clone()
    }

    fn max_texture_side(&self) -> Option<usize> {
        Some(self.device.limits().max_texture_dimension_2d as usize)
    }

    fn configure_surface(
        surface_state: &ExistingSurfaceState,
        render_state: &egui_wgpu::RenderState,
        config: &egui_wgpu::WgpuConfiguration,
    ) {
        let usage = if surface_state.supports_screenshot {
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_DST
        } else {
            wgpu::TextureUsages::RENDER_ATTACHMENT
        };
        let mut surf_config = wgpu::SurfaceConfiguration {
            usage,
            format: render_state.target_format,
            present_mode: config.present_mode,
            alpha_mode: surface_state.alpha_mode,
            view_formats: vec![render_state.target_format],
            ..surface_state
                .surface
                .get_default_config(
                    &render_state.adapter,
                    surface_state.width,
                    surface_state.height,
                )
                .expect("The surface isn't supported by this adapter")
        };
        if let Some(latency) = config.desired_maximum_frame_latency {
            surf_config.desired_maximum_frame_latency = latency;
        }
        surface_state
            .surface
            .configure(&render_state.device, &surf_config);
    }

    fn set_window(
        &mut self,
        viewport_id: ViewportId,
        window: Option<Arc<Window>>,
    ) -> std::result::Result<(), egui_wgpu::WgpuError> {
        if let Some(window) = window {
            let size = window.inner_size();
            if !self.surfaces.contains_key(&viewport_id) {
                let surface = self.instance.create_surface(window)?;
                self.add_surface(surface, viewport_id, size)?;
            }
        } else {
            self.surfaces.remove(&viewport_id);
            self.depth_texture_view.remove(&viewport_id);
            self.msaa_texture_view.remove(&viewport_id);
        }
        Ok(())
    }

    fn add_surface(
        &mut self,
        surface: wgpu::Surface<'static>,
        viewport_id: ViewportId,
        size: winit::dpi::PhysicalSize<u32>,
    ) -> std::result::Result<(), egui_wgpu::WgpuError> {
        let capabilities = surface.get_capabilities(&self.adapter);
        if capabilities.formats.is_empty() {
            return Err(egui_wgpu::WgpuError::NoSurfaceFormatsAvailable);
        }
        let render_state = if let Some(render_state) = &self.render_state {
            render_state
        } else {
            let target_format = egui_wgpu::preferred_framebuffer_format(&capabilities.formats)?;
            let renderer = egui_wgpu::Renderer::new(
                &self.device,
                target_format,
                self.depth_format,
                self.msaa_samples,
                self.dithering,
            );
            let available_adapters = self
                .instance
                .enumerate_adapters(wgpu::Backends::all())
                .into();
            let state = egui_wgpu::RenderState {
                adapter: self.adapter.clone(),
                available_adapters,
                device: self.device.clone(),
                queue: self.queue.clone(),
                target_format,
                renderer: Arc::new(egui::mutex::RwLock::new(renderer)),
            };
            self.render_state.get_or_insert(state)
        };
        let alpha_mode = if self.support_transparent_backbuffer {
            if capabilities
                .alpha_modes
                .contains(&wgpu::CompositeAlphaMode::PreMultiplied)
            {
                wgpu::CompositeAlphaMode::PreMultiplied
            } else if capabilities
                .alpha_modes
                .contains(&wgpu::CompositeAlphaMode::PostMultiplied)
            {
                wgpu::CompositeAlphaMode::PostMultiplied
            } else {
                wgpu::CompositeAlphaMode::Auto
            }
        } else {
            wgpu::CompositeAlphaMode::Auto
        };
        let supports_screenshot =
            !matches!(render_state.adapter.get_info().backend, wgpu::Backend::Gl);
        self.surfaces.insert(
            viewport_id,
            ExistingSurfaceState {
                surface,
                alpha_mode,
                width: size.width,
                height: size.height,
                supports_screenshot,
            },
        );
        let (Some(width), Some(height)) =
            (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
        else {
            return Ok(());
        };
        self.resize_and_generate_depth_texture_view_and_msaa_view(viewport_id, width, height);
        Ok(())
    }

    fn resize_and_generate_depth_texture_view_and_msaa_view(
        &mut self,
        viewport_id: ViewportId,
        width_in_pixels: NonZeroU32,
        height_in_pixels: NonZeroU32,
    ) {
        let width = width_in_pixels.get();
        let height = height_in_pixels.get();
        let Some(render_state) = self.render_state.as_ref() else {
            return;
        };
        let Some(surface_state) = self.surfaces.get_mut(&viewport_id) else {
            return;
        };
        surface_state.width = width;
        surface_state.height = height;
        Self::configure_surface(surface_state, render_state, &self.configuration);

        if let Some(depth_format) = self.depth_format {
            self.depth_texture_view.insert(
                viewport_id,
                render_state
                    .device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some("egui_depth_texture"),
                        size: wgpu::Extent3d {
                            width,
                            height,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: self.msaa_samples,
                        dimension: wgpu::TextureDimension::D2,
                        format: depth_format,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                            | wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats: &[depth_format],
                    })
                    .create_view(&wgpu::TextureViewDescriptor::default()),
            );
        }

        if self.msaa_samples > 1 {
            let texture_format = render_state.target_format;
            self.msaa_texture_view.insert(
                viewport_id,
                render_state
                    .device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some("egui_msaa_texture"),
                        size: wgpu::Extent3d {
                            width,
                            height,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: self.msaa_samples,
                        dimension: wgpu::TextureDimension::D2,
                        format: texture_format,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                        view_formats: &[texture_format],
                    })
                    .create_view(&wgpu::TextureViewDescriptor::default()),
            );
        }
    }

    fn on_window_resized(
        &mut self,
        viewport_id: ViewportId,
        width_in_pixels: NonZeroU32,
        height_in_pixels: NonZeroU32,
    ) {
        if self.surfaces.contains_key(&viewport_id) {
            self.resize_and_generate_depth_texture_view_and_msaa_view(
                viewport_id,
                width_in_pixels,
                height_in_pixels,
            );
        }
    }

    fn read_screen_rgba(
        capture_state: &ExistingCaptureState,
        render_state: &egui_wgpu::RenderState,
        output_frame: &wgpu::SurfaceTexture,
    ) -> Option<egui::ColorImage> {
        let tex = &capture_state.texture;
        let buffer = &capture_state.buffer;
        let mut encoder = render_state
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.copy_texture_to_buffer(
            tex.as_image_copy(),
            wgpu::ImageCopyBuffer {
                buffer,
                layout: wgpu::ImageDataLayout {
                    offset: 0,
                    bytes_per_row: Some(capture_state.padded_bytes_per_row),
                    rows_per_image: None,
                },
            },
            tex.size(),
        );
        encoder.copy_texture_to_texture(
            tex.as_image_copy(),
            output_frame.texture.as_image_copy(),
            tex.size(),
        );
        let id = render_state.queue.submit(Some(encoder.finish()));
        let buffer_slice = buffer.slice(..);
        let (sender, receiver) = std::sync::mpsc::channel();
        buffer_slice.map_async(wgpu::MapMode::Read, move |v| {
            drop(sender.send(v));
        });
        render_state
            .device
            .poll(wgpu::Maintain::WaitForSubmissionIndex(id));
        receiver.recv().ok()?.ok()?;

        let to_rgba = match tex.format() {
            wgpu::TextureFormat::Rgba8Unorm => [0, 1, 2, 3],
            wgpu::TextureFormat::Bgra8Unorm => [2, 1, 0, 3],
            _ => return None,
        };
        let mut pixels = Vec::with_capacity((tex.width() * tex.height()) as usize);
        for padded_row in buffer_slice
            .get_mapped_range()
            .chunks(capture_state.padded_bytes_per_row as usize)
        {
            let row = &padded_row[..capture_state.unpadded_bytes_per_row as usize];
            for color in row.chunks(4) {
                pixels.push(egui::Color32::from_rgba_premultiplied(
                    color[to_rgba[0]],
                    color[to_rgba[1]],
                    color[to_rgba[2]],
                    color[to_rgba[3]],
                ));
            }
        }
        buffer.unmap();
        Some(egui::ColorImage {
            size: [tex.width() as usize, tex.height() as usize],
            pixels,
        })
    }

    fn paint_and_update_textures(
        &mut self,
        viewport_id: ViewportId,
        pixels_per_point: f32,
        clear_color: [f32; 4],
        clipped_primitives: &[egui::ClippedPrimitive],
        textures_delta: &egui::TexturesDelta,
        capture: bool,
    ) -> (f32, Option<egui::ColorImage>) {
        let mut vsync_sec = 0.0_f32;
        let Some(render_state) = self.render_state.as_mut() else {
            return (vsync_sec, None);
        };
        let Some(surface_state) = self.surfaces.get(&viewport_id) else {
            return (vsync_sec, None);
        };
        let mut encoder = render_state
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("encoder"),
            });
        let screen_descriptor = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [surface_state.width, surface_state.height],
            pixels_per_point,
        };
        let user_cmd_bufs = {
            let mut renderer = render_state.renderer.write();
            for (id, image_delta) in &textures_delta.set {
                renderer.update_texture(
                    &render_state.device,
                    &render_state.queue,
                    *id,
                    image_delta,
                );
            }
            renderer.update_buffers(
                &render_state.device,
                &render_state.queue,
                &mut encoder,
                clipped_primitives,
                &screen_descriptor,
            )
        };
        let capture = capture && surface_state.supports_screenshot;
        let start = Instant::now();
        let output_frame = surface_state.surface.get_current_texture();
        vsync_sec += start.elapsed().as_secs_f32();

        let output_frame = match output_frame {
            Ok(frame) => frame,
            Err(err) => match (*self.configuration.on_surface_error)(err) {
                egui_wgpu::SurfaceErrorAction::RecreateSurface => {
                    Self::configure_surface(surface_state, render_state, &self.configuration);
                    return (vsync_sec, None);
                }
                egui_wgpu::SurfaceErrorAction::SkipFrame => return (vsync_sec, None),
            },
        };

        {
            let renderer = render_state.renderer.read();
            let frame_view = if capture {
                match &mut self.screen_capture_state {
                    Some(state) if state.texture.size() == output_frame.texture.size() => {}
                    slot => {
                        *slot = Some(ExistingCaptureState::new(
                            &render_state.device,
                            &output_frame.texture,
                        ));
                    }
                }
                self.screen_capture_state
                    .as_ref()
                    .map_or(&output_frame.texture, |state| &state.texture)
                    .create_view(&wgpu::TextureViewDescriptor::default())
            } else {
                output_frame
                    .texture
                    .create_view(&wgpu::TextureViewDescriptor::default())
            };
            let (view, resolve_target) = (self.msaa_samples > 1)
                .then_some(self.msaa_texture_view.get(&viewport_id))
                .flatten()
                .map_or((&frame_view, None), |tv| (tv, Some(&frame_view)));
            let render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("egui_render"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    resolve_target,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: f64::from(clear_color[0]),
                            g: f64::from(clear_color[1]),
                            b: f64::from(clear_color[2]),
                            a: f64::from(clear_color[3]),
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: self.depth_texture_view.get(&viewport_id).map(|view| {
                    wgpu::RenderPassDepthStencilAttachment {
                        view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Discard,
                        }),
                        stencil_ops: None,
                    }
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            renderer.render(
                &mut render_pass.forget_lifetime(),
                clipped_primitives,
                &screen_descriptor,
            );
        }

        {
            let mut renderer = render_state.renderer.write();
            for id in &textures_delta.free {
                renderer.free_texture(id);
            }
        }

        let encoded = encoder.finish();
        let start = Instant::now();
        render_state
            .queue
            .submit(user_cmd_bufs.into_iter().chain([encoded]));
        vsync_sec += start.elapsed().as_secs_f32();

        let screenshot = if capture {
            self.screen_capture_state
                .as_ref()
                .and_then(|state| Self::read_screen_rgba(state, render_state, &output_frame))
        } else {
            None
        };

        let start = Instant::now();
        output_frame.present();
        vsync_sec += start.elapsed().as_secs_f32();

        (vsync_sec, screenshot)
    }

    fn gc_viewports(&mut self, active_viewports: &ViewportIdSet) {
        self.surfaces.retain(|id, _| active_viewports.contains(id));
        self.depth_texture_view
            .retain(|id, _| active_viewports.contains(id));
        self.msaa_texture_view
            .retain(|id, _| active_viewports.contains(id));
    }

    fn destroy(&mut self) {
        self.surfaces.clear();
        self.depth_texture_view.clear();
        self.msaa_texture_view.clear();
        self.screen_capture_state = None;
    }
}
