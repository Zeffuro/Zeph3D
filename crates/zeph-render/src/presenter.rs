use std::time::Duration;

use anyhow::{Context, Result, ensure};
use glam::{Mat4, Quat, Vec3};
use zeph_rhi::{
    Draw, Extent, Frame, FrameStatus, LightingFrame, Renderer, TextureHandle, Vertex,
    VisibilityFrame,
};
use zeph_scene::{LocalTransform, Runtime, Spin, Visual};

use crate::{
    Geometry, PickTarget, Project, Projection, ViewStyle, colliders, entity_runtime, geometry,
    hybrid, materials, scene_gameplay, scene_plugin, scene_scripted, scene_visibility,
};
use crate::{
    scene_lighting::{LightingOverrides, PreparedLighting},
    skinned::SkinnedGeometry,
};

pub struct SceneRenderer {
    scene: usize,
    runtime: Option<Runtime>,
    vertices: Vec<Vertex>,
    elapsed: Duration,
    camera: Camera,
    pick_geometry: Option<(Extent, usize)>,
    selected: Option<PickTarget>,
    collider_debug: bool,
    skinning: Option<SkinnedGeometry>,
    lighting: Option<PreparedLighting>,
}

pub struct SceneFrame<'a> {
    pub clear: [f32; 4],
    pub vertices: &'a [Vertex],
    textured_start: u32,
    lighting: Option<LightingFrame<'a>>,
    visibility: Option<VisibilityFrame<'a>>,
}

impl SceneFrame<'_> {
    pub fn vertex_count(&self) -> usize {
        self.lighting
            .map_or(self.vertices.len(), |lighting| lighting.vertices.len())
    }

    pub fn submit(
        self,
        renderer: &mut dyn Renderer,
        texture: Option<TextureHandle>,
    ) -> Result<FrameStatus> {
        self.with_frame(texture, |frame| renderer.draw(frame))
    }

    pub fn with_frame<T>(
        self,
        texture: Option<TextureHandle>,
        use_frame: impl FnOnce(Frame<'_>) -> Result<T>,
    ) -> Result<T> {
        let total = self.vertices.len() as u32;
        let first = self.textured_start;
        ensure!(
            first == total || texture.is_some(),
            "scene texture was not uploaded"
        );
        let draws = [
            Draw {
                first_vertex: 0,
                vertex_count: first,
                texture: None,
            },
            Draw {
                first_vertex: first,
                vertex_count: total - first,
                texture,
            },
        ];
        let start = usize::from(first == 0);
        let end = if first == total { 1 } else { 2 };
        use_frame(Frame {
            clear: self.clear,
            vertices: self.vertices,
            draws: &draws[start..end],
            lighting: self.lighting,
            visibility: self.visibility,
        })
    }
}

impl SceneRenderer {
    pub fn new(project: &Project, scene: usize) -> Result<Self> {
        let definition = project
            .scenes
            .get(scene)
            .context("scene index outside project")?;
        let geometry = &definition.geometry;
        let runtime = if matches!(
            geometry,
            Geometry::SpriteTiles(_)
                | Geometry::SpatialAudio(_)
                | Geometry::HdrLighting(_)
                | Geometry::VisibilityGrid {}
        ) {
            None
        } else {
            Some(Self::world_runtime(geometry, project)?)
        };
        let mut camera = Camera::new(definition.projection);
        if matches!(geometry, Geometry::Physics3d(_)) {
            camera.distance = 7.2;
        }
        if definition.is_visibility() {
            camera.distance = 6.4;
        }
        let lighting = if let Geometry::HdrLighting(scene) = geometry {
            camera.distance = 7.8;
            camera.yaw = 0.58;
            camera.pitch = -0.58;
            Some(PreparedLighting::new(project, scene, definition.style)?)
        } else {
            None
        };
        if matches!(geometry, Geometry::GameplayReload {}) {
            if definition.projection == Projection::Perspective {
                camera.yaw = 0.14;
                camera.pitch = -0.22;
            }
            camera.distance = 5.2;
        }
        Ok(Self {
            scene,
            runtime,
            vertices: Vec::new(),
            elapsed: Duration::ZERO,
            camera,
            pick_geometry: None,
            selected: None,
            collider_debug: false,
            skinning: matches!(geometry, Geometry::Skinned(_)).then(SkinnedGeometry::default),
            lighting,
        })
    }

    fn world_runtime(geometry: &Geometry, project: &Project) -> Result<Runtime> {
        let mut runtime = Runtime::default();
        match geometry {
            Geometry::Clear { .. }
            | Geometry::SpriteTiles(_)
            | Geometry::SpatialAudio(_)
            | Geometry::HdrLighting(_)
            | Geometry::VisibilityGrid {} => {}
            Geometry::Physics2d(scene) => scene.spawn(&mut runtime)?,
            Geometry::Physics3d(scene) => scene.spawn(&mut runtime)?,
            Geometry::Entities(scene) => entity_runtime::spawn(&mut runtime, project, scene)?,
            Geometry::GameplayReload {} => {
                runtime.spawn_gameplay_actor(Vec3::splat(0.34))?;
            }
            Geometry::ScriptedMotion { script: _script } => {
                runtime.spawn_scripted_motion(
                    #[cfg(feature = "luau")]
                    _script.as_str(),
                    #[cfg(feature = "luau")]
                    project
                        .scripts
                        .get(_script)
                        .with_context(|| format!("missing script {_script}"))?,
                )?;
            }
            Geometry::PluginMotion { plugin } => {
                runtime
                    .spawn_plugin_motion(
                        #[cfg(feature = "wasm")]
                        project
                            .plugins
                            .get(plugin)
                            .with_context(|| format!("missing plugin {plugin}"))?,
                    )
                    .with_context(|| format!("initialize plugin {plugin}"))?;
            }
            Geometry::Skinned(_) => {
                runtime.spawn(None, LocalTransform::default(), None, Some(Visual::Skinned))?;
            }
            Geometry::Triangle {} => {
                runtime.spawn(
                    None,
                    LocalTransform::default(),
                    None,
                    Some(Visual::Triangle),
                )?;
            }
            Geometry::TexturedQuad { .. } => {
                for (x, scale) in [(-0.55, 1.0), (1.25, 0.14)] {
                    runtime.spawn(
                        None,
                        LocalTransform {
                            translation: Vec3::new(x, 0.0, 0.0),
                            scale: Vec3::splat(scale),
                            ..Default::default()
                        },
                        None,
                        Some(Visual::Quad),
                    )?;
                }
            }
            Geometry::Cube {
                spin_radians_per_second,
            } => {
                runtime.spawn(
                    None,
                    LocalTransform::default(),
                    Some(spin(*spin_radians_per_second)),
                    Some(Visual::Cube),
                )?;
            }
            Geometry::Hierarchy {
                spin_radians_per_second,
            } => {
                let root = runtime.spawn(
                    None,
                    LocalTransform::default(),
                    Some(spin(*spin_radians_per_second)),
                    None,
                )?;
                for (x, scale, roll) in [(-1.25, 0.60, -0.15), (1.15, 0.42, 0.27)] {
                    runtime.spawn(
                        Some(root),
                        LocalTransform {
                            translation: Vec3::new(x, 0.0, 0.0),
                            rotation: Quat::from_rotation_z(roll),
                            scale: Vec3::splat(scale),
                        },
                        None,
                        Some(Visual::Cube),
                    )?;
                }
            }
            Geometry::MaterialSpheres { spheres } => {
                for (index, sphere) in spheres.iter().enumerate() {
                    runtime.spawn(
                        None,
                        LocalTransform {
                            translation: Vec3::from_array(sphere.position),
                            scale: Vec3::splat(sphere.radius),
                            ..Default::default()
                        },
                        None,
                        Some(Visual::Sphere(index as u32)),
                    )?;
                }
            }
            Geometry::Mesh {
                asset,
                spin_radians_per_second,
            } => {
                spawn_mesh(&mut runtime, project, asset, *spin_radians_per_second)?;
            }
            Geometry::Hybrid(scene) => {
                spawn_mesh(
                    &mut runtime,
                    project,
                    &scene.mesh,
                    scene.spin_radians_per_second,
                )?;
                for (index, sprite) in scene.sprites.iter().enumerate() {
                    runtime.spawn(
                        None,
                        LocalTransform {
                            translation: Vec3::from_array(sprite.position),
                            ..Default::default()
                        },
                        None,
                        Some(Visual::Sprite(index as u32)),
                    )?;
                }
            }
        }
        Ok(runtime)
    }

    pub fn scene_index(&self) -> usize {
        self.scene
    }

    pub fn configure_lighting(&mut self, settings: LightingOverrides) -> Result<()> {
        if !settings.is_empty() {
            self.lighting
                .as_mut()
                .context("scene has no HDR lighting")?
                .configure(settings)?;
        }
        Ok(())
    }

    pub fn cycle_lighting_view(&mut self) {
        if let Some(lighting) = &mut self.lighting {
            lighting.cycle_view();
        }
    }

    pub fn cycle_environment(&mut self) {
        if let Some(lighting) = &mut self.lighting {
            lighting.cycle_environment();
        }
    }

    pub fn adjust_exposure(&mut self, delta: f32) {
        if let Some(lighting) = &mut self.lighting {
            lighting.adjust_exposure(delta);
        }
    }

    /// # Safety
    /// The library must be trusted code that obeys the gameplay ABI.
    #[cfg(all(feature = "gameplay-reload", debug_assertions))]
    pub unsafe fn reload_gameplay(&mut self, path: &std::path::Path) -> Result<u64> {
        let runtime = self
            .runtime
            .as_mut()
            .context("scene has no gameplay actor")?;
        unsafe { runtime.reload_gameplay(path) }
    }

    pub fn orbit(&mut self, yaw: f32, pitch: f32) {
        self.camera.yaw = (self.camera.yaw + yaw).rem_euclid(std::f32::consts::TAU);
        self.camera.pitch = (self.camera.pitch + pitch).clamp(-1.4, 1.4);
    }

    pub fn zoom(&mut self, step: f32) {
        self.camera.distance = (self.camera.distance + step).clamp(3.0, 12.0);
    }

    pub fn toggle_projection(&mut self) {
        self.camera.projection = match self.camera.projection {
            Projection::Perspective => Projection::Isometric,
            Projection::Isometric => Projection::Perspective,
        };
    }

    pub fn toggle_collider_debug(&mut self) {
        self.collider_debug = !self.collider_debug;
    }

    pub fn pick(&mut self, extent: Extent, cursor: [f64; 2]) -> Option<PickTarget> {
        let Some((render_extent, mesh_vertices)) = self.pick_geometry else {
            return self.selected;
        };
        if extent != render_extent {
            return self.selected;
        }
        self.selected = hybrid::pick(&self.vertices, mesh_vertices, extent, cursor);
        self.selected
    }

    pub fn invalidate_pick_frame(&mut self) {
        self.pick_geometry = None;
    }

    pub fn frame<'a>(
        &'a mut self,
        project: &Project,
        extent: Extent,
        elapsed: Duration,
    ) -> Result<SceneFrame<'a>> {
        self.frame_sampled(project, extent, elapsed, false)
    }

    pub fn frame_at_current_pose<'a>(
        &'a mut self,
        project: &Project,
        extent: Extent,
        elapsed: Duration,
    ) -> Result<SceneFrame<'a>> {
        self.frame_sampled(project, extent, elapsed, true)
    }

    fn frame_sampled<'a>(
        &'a mut self,
        project: &Project,
        extent: Extent,
        elapsed: Duration,
        current_pose: bool,
    ) -> Result<SceneFrame<'a>> {
        zeph_profile::scope!("Scene advance and extraction");
        let delta = elapsed
            .checked_sub(self.elapsed)
            .context("scene frame time went backwards")?;
        if let Some(runtime) = &mut self.runtime {
            if current_pose {
                runtime.advance_current_pose(delta)?;
            } else {
                runtime.advance(delta)?;
            }
        }
        self.elapsed = elapsed;
        self.vertices.clear();
        self.pick_geometry = None;
        let scene = project
            .scenes
            .get(self.scene)
            .context("scene index outside project")?;
        if extent.has_area() {
            if let Geometry::SpriteTiles(definition) = &scene.geometry {
                definition.append_vertices(extent, &mut self.vertices);
            } else if let Some(audio) = scene.audio() {
                audio.append_vertices(
                    self.camera.projection(extent, scene.style),
                    elapsed.as_secs_f32(),
                    &mut self.vertices,
                );
            } else if let Some(runtime) = &mut self.runtime {
                let view = self.camera.projection(extent, scene.style);
                if matches!(scene.geometry, Geometry::GameplayReload {}) {
                    scene_gameplay::track(view, &mut self.vertices);
                }
                if matches!(scene.geometry, Geometry::ScriptedMotion { .. }) {
                    scene_scripted::deck(view, &mut self.vertices);
                }
                if matches!(scene.geometry, Geometry::PluginMotion { .. }) {
                    scene_plugin::tracks(view, &mut self.vertices);
                }
                runtime.with_render_world(|world| -> Result<()> {
                    for instance in world.instances() {
                        match instance.visual {
                            Visual::Triangle => geometry::triangle(extent, &mut self.vertices),
                            Visual::Quad => {
                                geometry::quad(view.clip * instance.transform, &mut self.vertices)
                            }
                            Visual::Cube => {
                                geometry::cube(view.clip * instance.transform, &mut self.vertices)
                            }
                            Visual::GameplayActor => materials::ball(
                                view,
                                instance.transform,
                                [1.0, 0.48, 0.12, 1.0],
                                &mut self.vertices,
                            ),
                            Visual::ScriptedActor(index) => scene_scripted::actor(
                                index,
                                view,
                                instance.transform,
                                &mut self.vertices,
                            ),
                            Visual::PluginActor(index) => scene_plugin::shuttle(
                                index,
                                view,
                                instance.transform,
                                &mut self.vertices,
                            ),
                            Visual::Sphere(index) => {
                                let Geometry::MaterialSpheres { spheres } = &scene.geometry else {
                                    anyhow::bail!(
                                        "sphere instance outside a material sphere scene"
                                    );
                                };
                                let sphere = spheres
                                    .get(index as usize)
                                    .context("missing sphere material")?;
                                materials::sphere(
                                    view,
                                    instance.transform,
                                    sphere,
                                    &mut self.vertices,
                                );
                            }
                            Visual::Mesh(index) => {
                                let mesh = project
                                    .meshes
                                    .get(index as usize)
                                    .context("missing cooked mesh")?;
                                materials::mesh(view, instance.transform, mesh, &mut self.vertices);
                            }
                            Visual::Skinned => {
                                let Geometry::Skinned(definition) = &scene.geometry else {
                                    anyhow::bail!("skin instance outside an animated scene");
                                };
                                let asset = project
                                    .skins
                                    .get(&definition.asset)
                                    .context("missing cooked animation")?;
                                let skinning = self
                                    .skinning
                                    .as_mut()
                                    .context("missing animation sampler")?;
                                let deformed =
                                    skinning.sample(definition, asset, world.sample_seconds())?;
                                materials::deformed_mesh(
                                    view,
                                    instance.transform,
                                    deformed,
                                    asset.indices(),
                                    asset.material(),
                                    &mut self.vertices,
                                );
                            }
                            Visual::Sprite(_) => {}
                            Visual::Collider(index) => match &scene.geometry {
                                Geometry::Physics2d(definition) => colliders::draw_2d(
                                    &definition.bodies[index as usize],
                                    instance.transform,
                                    extent,
                                    self.collider_debug,
                                    &mut self.vertices,
                                ),
                                Geometry::Physics3d(definition) => colliders::draw_3d(
                                    &definition.bodies[index as usize],
                                    instance.transform,
                                    view,
                                    extent,
                                    self.collider_debug,
                                    &mut self.vertices,
                                ),
                                _ => anyhow::bail!("collider instance outside a physics scene"),
                            },
                        }
                    }
                    if let Geometry::Hybrid(definition) = &scene.geometry {
                        let mesh_vertices = self.vertices.len();
                        self.pick_geometry = Some((extent, mesh_vertices));
                        hybrid::append_sprites(
                            definition,
                            world.instances(),
                            view.clip,
                            self.camera.orientation(),
                            self.selected,
                            &mut self.vertices,
                        );
                    }
                    Ok(())
                })?;
            }
        }
        ensure!(
            self.vertices.len() <= zeph_rhi::MAX_VERTICES,
            "scene exceeds the vertex submission limit"
        );
        Ok(SceneFrame {
            clear: scene.clear(elapsed.as_secs_f32()),
            vertices: &self.vertices,
            textured_start: self.pick_geometry.map_or_else(
                || {
                    if scene.texture_id().is_some() {
                        0
                    } else {
                        self.vertices.len() as u32
                    }
                },
                |(_, mesh_vertices)| mesh_vertices as u32,
            ),
            lighting: self
                .lighting
                .as_ref()
                .filter(|_| extent.has_area())
                .map(|scene_lighting| {
                    scene_lighting.frame(
                        self.camera.projection(extent, scene.style),
                        elapsed.as_secs_f32(),
                    )
                }),
            visibility: (extent.has_area() && scene.is_visibility())
                .then(|| scene_visibility::frame(self.camera.projection(extent, scene.style).clip))
                .transpose()?,
        })
    }
}

fn spawn_mesh(
    runtime: &mut Runtime,
    project: &Project,
    asset: &zeph_asset::AssetId,
    rate: f32,
) -> Result<()> {
    let mesh = *project
        .mesh_ids
        .get(asset)
        .with_context(|| format!("missing asset {asset}"))?;
    runtime.spawn(
        None,
        LocalTransform::default(),
        Some(spin(rate)),
        Some(Visual::Mesh(mesh)),
    )?;
    Ok(())
}

fn spin(rate: f32) -> Spin {
    let rate = f64::from(rate);
    Spin {
        yaw: 0.65,
        pitch: 0.5,
        yaw_rate: rate,
        pitch_rate: rate * 0.75,
    }
}

struct Camera {
    yaw: f32,
    pitch: f32,
    distance: f32,
    projection: Projection,
}

impl Camera {
    fn new(projection: Projection) -> Self {
        let (yaw, pitch) = match projection {
            Projection::Perspective => (0.0, 0.0),
            Projection::Isometric => (std::f32::consts::FRAC_PI_4, -(1.0 / 3.0_f32.sqrt()).asin()),
        };
        Self {
            yaw,
            pitch,
            distance: 4.7,
            projection,
        }
    }

    fn orientation(&self) -> Quat {
        Quat::from_rotation_y(self.yaw) * Quat::from_rotation_x(self.pitch)
    }

    fn projection(&self, extent: Extent, style: ViewStyle) -> materials::View {
        let aspect = extent.width as f32 / extent.height as f32;
        let fov = 2.0 * (0.40_f32.tan() / aspect.min(1.0)).atan();
        let eye = self.orientation() * Vec3::Z * self.distance;
        let view = Mat4::look_at_rh(eye, Vec3::ZERO, Vec3::Y);
        let projection = match self.projection {
            Projection::Perspective => Mat4::perspective_infinite_reverse_rh(fov, aspect, 0.1),
            Projection::Isometric => {
                let half_height = self.distance * (fov * 0.5).tan();
                let half_width = half_height * aspect;
                Mat4::orthographic_rh(
                    -half_width,
                    half_width,
                    -half_height,
                    half_height,
                    24.0,
                    0.1,
                )
            }
        };
        materials::View {
            clip: projection * view,
            eye,
            style,
            orthographic: self.projection == Projection::Isometric,
        }
    }
}
