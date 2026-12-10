use std::{borrow::Cow, cell::RefCell, rc::Rc, time::Instant};

use crate::{
    kurbo::Vec2,
    prelude::*,
    vello,
    wgpu::{self, CommandEncoderDescriptor, TextureViewDescriptor},
};
use rosin_core::viewport::Viewport;
use windows::Win32::{Foundation::HWND, UI::HiDpi::GetDpiForWindow};

pub(crate) struct ViewportContainer<S: Sync + 'static> {
    viewport: Viewport<S, WindowHandle>,
    app_state: Rc<RefCell<S>>,
    gpu_ctx: Rc<GpuCtx>,
    vello_renderer: Rc<RefCell<vello::Renderer>>,
    surface: Option<wgpu::Surface<'static>>,
    vello_texture: Option<wgpu::Texture>,
    surface_format: Option<wgpu::TextureFormat>,
    wgpufn: Option<fn(&S, &mut WgpuCtx<'_>)>,
    wgpu_deps: Option<DependencyMap>,
    needs_config: bool,
    last_frame: Option<Instant>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PointerKind {
    Down,
    Up,
    Move,
    Leave,
    Wheel,
}

pub(crate) trait ViewportTrait {
    fn init_viewport(&mut self, handle: &WindowHandle);
    fn render(&mut self, handle: &WindowHandle);
    fn create_window(&mut self, desc: Box<dyn std::any::Any + Send + Sync>);
    fn input_event(&mut self, kind: PointerKind, event: &PointerEvent, handle: &WindowHandle) -> bool;
    fn timer_event(&mut self, node: NodeId, handle: &WindowHandle) -> bool;
    fn command_event(&mut self, node: Option<NodeId>, command: CommandId, handle: &WindowHandle) -> bool;
    fn keyboard_event(&mut self, keyboard_event: &KeyboardEvent, handle: &WindowHandle) -> bool;
    fn change_event(&mut self, node: NodeId, handle: &WindowHandle) -> bool;
    fn anim_frame(&mut self, handle: &WindowHandle) -> bool;
    fn file_dialog_event(&mut self, node: NodeId, response: FileDialogResponse, handle: &WindowHandle) -> bool;
    /*
    fn dispatch_and_redraw(&mut self);
    fn update_layer(&mut self);
    fn reload_assets(&mut self);
    fn close(&mut self) -> bool;
    fn window_event(&mut self, kind: WindowEvent, handle: &WindowHandle) -> bool;
    fn translation_map(&self) -> TranslationMap;
    fn build_accesskit_update(&mut self) -> Result<TreeUpdate, AccessKitUpdateError>;
    fn accessibility_action_event(&mut self, request: ActionRequest, handle: &WindowHandle) -> bool;
     */
}

impl<S: Sync + 'static> ViewportContainer<S> {
    pub(crate) fn new(
        desc: &WindowDesc<S>,
        app_state: Rc<RefCell<S>>,
        translations: TranslationMap,
        gpu_ctx: Rc<GpuCtx>,
        vello_renderer: Rc<RefCell<vello::Renderer>>,
    ) -> Self {
        Self {
            viewport: Viewport::new(desc.viewfn, desc.size, Vec2::new(1.0, 1.0), translations),
            app_state,
            needs_config: true,
            gpu_ctx,
            vello_renderer,
            surface: None,
            surface_format: None,
            vello_texture: None,
            wgpufn: desc.wgpufn,
            wgpu_deps: Some(DependencyMap::default()),
            last_frame: None,
        }
    }
}

impl<S: Sync + 'static> ViewportTrait for ViewportContainer<S> {
    fn init_viewport(&mut self, handle: &WindowHandle) {
        let mut state = self.app_state.borrow_mut();
        let _ = self.viewport.frame(&*state);
        let _ = self.viewport.dispatch_event_queue(&mut state, handle);
    }

    fn render(&mut self, handle: &WindowHandle) {
        let hwnd = handle.0.view.try_on_thread(|v| v.hwnd()).unwrap();

        let size = get_client_size(hwnd);
        if size == (0, 0) {
            return;
        };

        if self.surface.is_none() {
            self.surface = match self.gpu_ctx.instance.create_surface(handle.clone()) {
                Ok(s) => Some(s),
                Err(e) => todo!("could not create surface; err info: {e:?}"),
            }
        };

        let scale = unsafe { GetDpiForWindow(hwnd) } as f64 / 96.0;
        let scale = crate::kurbo::Vec2::new(scale, scale);

        if scale != self.viewport.get_scale() {
            self.viewport.set_scale(scale);
            self.needs_config = true;
        }

        let scale_independent = crate::kurbo::Size::new(size.0 as f64 / scale.x, size.1 as f64 / scale.y);

        if scale_independent != self.viewport.get_size() {
            self.viewport.set_size(scale_independent);
            self.needs_config = true;
        }

        let Some(surface) = self.surface.as_ref() else { return };

        if self.needs_config {
            let capabilities = surface.get_capabilities(&self.gpu_ctx.adapter);

            let Some(format) = capabilities
                .formats
                .into_iter()
                .find(|f| matches!(f, wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Bgra8Unorm))
            else {
                return;
            };

            self.surface_format = Some(format);

            let alpha_mode = if capabilities
                .alpha_modes
                .into_iter()
                .find(|mode| mode == &wgpu::CompositeAlphaMode::PostMultiplied)
                .is_some()
            {
                wgpu::CompositeAlphaMode::PostMultiplied
            } else {
                wgpu::CompositeAlphaMode::Opaque
            };

            let config = wgpu::SurfaceConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                format,
                color_space: wgpu::SurfaceColorSpace::Auto,
                width: size.0,
                height: size.1,
                present_mode: wgpu::PresentMode::AutoVsync,
                alpha_mode,
                view_formats: vec![],
                desired_maximum_frame_latency: 2,
            };

            surface.configure(&self.gpu_ctx.device, &config);

            self.vello_texture = Some(self.gpu_ctx.device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            }));

            self.needs_config = false;
        }

        let texture = match surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(tex) | wgpu::CurrentSurfaceTexture::Suboptimal(tex) => tex,
            _ => {
                self.needs_config = true;
                return;
            }
        };

        let mut state = self.app_state.borrow_mut();
        let scene = self.viewport.frame(&state);

        // Run WGPU Callback
        if let Some(wgpufn) = self.wgpufn {
            let target = texture.texture.create_view(&TextureViewDescriptor::default());
            let mut encoder = self.gpu_ctx.device.create_command_encoder(&CommandEncoderDescriptor {
                label: Some("Callback Encoder"),
            });

            let mut render_ctx = WgpuCtx {
                device: &self.gpu_ctx.device,
                queue: &self.gpu_ctx.queue,
                target: &target,
                target_format: texture.texture.format(),
                encoder: &mut encoder,
            };

            let wgpu_deps = self.wgpu_deps.take().unwrap_or_default().cleared().read_scope(|| {
                wgpufn(&state, &mut render_ctx);
            });
            self.wgpu_deps = Some(wgpu_deps);

            self.gpu_ctx.queue.submit(Some(encoder.finish()));
        }

        let Some(vello_texture) = self.vello_texture.as_ref() else { return };
        let vello_view = vello_texture.create_view(&Default::default());

        let params = vello::RenderParams {
            base_color: vello::peniko::Color::TRANSPARENT,
            width: size.0,
            height: size.1,
            antialiasing_method: vello::AaConfig::Msaa16,
        };

        let res = self
            .vello_renderer
            .borrow_mut()
            .render_to_texture(&self.gpu_ctx.device, &self.gpu_ctx.queue, scene, &vello_view, &params);
        if res.is_err() {
            eprintln!("failed to render");
            self.needs_config = true;
            return;
        }

        let surface_view = texture.texture.create_view(&Default::default());

        let mut encoder = self.gpu_ctx.device.create_command_encoder(&wgpu::wgt::CommandEncoderDescriptor::default());

        if self.wgpufn.is_some() {
            // Init custom compositor if needed
            let mut compositor = self.gpu_ctx.compositor.custom.borrow_mut();
            let compositor = compositor.get_or_insert_with(|| {
                let shader = self.gpu_ctx.device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("Rosin Compositor Shader"),
                    source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(crate::gpu::COMPOSITE_SHADER)),
                });

                let layout = self.gpu_ctx.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("Rosin Compositor Layout"),
                    entries: &[
                        wgpu::BindGroupLayoutEntry {
                            binding: 0,
                            visibility: wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Texture {
                                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                                view_dimension: wgpu::TextureViewDimension::D2,
                                multisampled: false,
                            },
                            count: None,
                        },
                        wgpu::BindGroupLayoutEntry {
                            binding: 1,
                            visibility: wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                            count: None,
                        },
                    ],
                });

                let pipeline_layout = self.gpu_ctx.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("Rosin Compositor Pipeline Layout"),
                    bind_group_layouts: &[Some(&layout)],
                    immediate_size: 0,
                });

                let pipeline = self.gpu_ctx.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("Rosin Compositor Pipeline"),
                    layout: Some(&pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some("vs_main"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some("fs_main"),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: self.surface_format.unwrap(), // surface format is ALWAYS some
                            blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    primitive: wgpu::PrimitiveState::default(),
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                });

                let sampler = self.gpu_ctx.device.create_sampler(&wgpu::SamplerDescriptor {
                    label: Some("Rosin Compositor Sampler"),
                    address_mode_u: wgpu::AddressMode::ClampToEdge,
                    address_mode_v: wgpu::AddressMode::ClampToEdge,
                    mag_filter: wgpu::FilterMode::Linear,
                    min_filter: wgpu::FilterMode::Linear,
                    ..Default::default()
                });

                OverlayPipeline { pipeline, layout, sampler }
            });

            // Queue gpu commands
            let bind_group = self.gpu_ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Compositor Bind Group"),
                layout: &compositor.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&vello_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&compositor.sampler),
                    },
                ],
            });

            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Rosin UI Composite Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &surface_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&compositor.pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.draw(0..3, 0..1);
        } else {
            let mut blitter = self.gpu_ctx.compositor.blitter.borrow_mut();
            let blitter = blitter.get_or_insert_with(|| wgpu::util::TextureBlitter::new(&self.gpu_ctx.device, self.surface_format.unwrap()));

            blitter.copy(&self.gpu_ctx.device, &mut encoder, &vello_view, &surface_view);
        }

        self.gpu_ctx.queue.submit(Some(encoder.finish()));
        self.gpu_ctx.queue.present(texture);

        let _ = self.viewport.dispatch_event_queue(&mut state, handle);
    }

    fn input_event(&mut self, kind: PointerKind, event: &PointerEvent, handle: &WindowHandle) -> bool {
        match kind {
            PointerKind::Wheel => self.viewport.queue_pointer_wheel_event(event),
            PointerKind::Down => self.viewport.queue_pointer_down_event(event),
            PointerKind::Move => self.viewport.queue_pointer_move_event(event),
            PointerKind::Leave => self.viewport.queue_pointer_leave_event(),
            PointerKind::Up => self.viewport.queue_pointer_up_event(event),
        };

        self.viewport.dispatch_event_queue(&mut self.app_state.borrow_mut(), handle);

        return !self.viewport.is_idle() || self.wgpu_deps.as_ref().is_some_and(|d| d.any_changed());
    }

    fn timer_event(&mut self, node: NodeId, handle: &WindowHandle) -> bool {
        self.viewport.queue_timer_event(node);

        self.viewport.dispatch_event_queue(&mut self.app_state.borrow_mut(), handle);

        return !self.viewport.is_idle() || self.wgpu_deps.as_ref().is_some_and(|d| d.any_changed());
    }

    fn command_event(&mut self, node: Option<NodeId>, command: CommandId, handle: &WindowHandle) -> bool {
        self.viewport.queue_command_event(node, command);

        self.viewport.dispatch_event_queue(&mut self.app_state.borrow_mut(), handle);

        return !self.viewport.is_idle() || self.wgpu_deps.as_ref().is_some_and(|d| d.any_changed());
    }

    fn create_window(&mut self, desc: Box<dyn std::any::Any + Send + Sync>) {
        let Ok(desc) = desc.downcast::<WindowDesc<S>>() else {
            eprintln!("wrong WindowDesc type - rosin::platform::ViewportContainer::create_window()");
            return;
        };

        let translation_map = self.viewport.get_translation_map();

        super::app::AppLauncher::<S>::open_window(&desc, &translation_map, self.app_state.clone(), self.gpu_ctx.clone(), self.vello_renderer.clone());
    }

    fn keyboard_event(&mut self, keyboard_event: &KeyboardEvent, handle: &WindowHandle) -> bool {
        self.viewport.queue_keyboard_event(keyboard_event);

        self.viewport.dispatch_event_queue(&mut self.app_state.borrow_mut(), handle);

        return !self.viewport.is_idle() || self.wgpu_deps.as_ref().is_some_and(|d| d.any_changed());
    }

    fn change_event(&mut self, node: NodeId, handle: &WindowHandle) -> bool {
        self.viewport.queue_change_event(node);

        self.viewport.dispatch_event_queue(&mut self.app_state.borrow_mut(), handle);

        return !self.viewport.is_idle() || self.wgpu_deps.as_ref().is_some_and(|d| d.any_changed());
    }

    fn file_dialog_event(&mut self, node: NodeId, response: FileDialogResponse, handle: &WindowHandle) -> bool {
        self.viewport.queue_file_dialog_event(node, response);

        self.viewport.dispatch_event_queue(&mut self.app_state.borrow_mut(), handle);

        return !self.viewport.is_idle() || self.wgpu_deps.as_ref().is_some_and(|d| d.any_changed());
    }

    fn anim_frame(&mut self, handle: &WindowHandle) -> bool {
        let now = Instant::now();

        if let Some(last) = self.last_frame {
            let frame_time = now.duration_since(last);
            self.viewport.queue_animation_events(frame_time);
        }
        self.last_frame = Some(now);

        self.viewport.dispatch_event_queue(&mut self.app_state.borrow_mut(), handle);

        return !self.viewport.is_idle() || self.wgpu_deps.as_ref().is_some_and(|d| d.any_changed());
    }
}

pub(crate) fn get_client_size(hwnd: HWND) -> (u32, u32) {
    let mut rect = windows::Win32::Foundation::RECT::default();

    let res = unsafe { windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &raw mut rect) };

    if res.is_err() {
        return (0, 0);
    };

    ((rect.right - rect.left) as u32, (rect.bottom - rect.top) as u32)
}
