use super::*;
use std::collections::BTreeMap;

const MAX_STEPS: usize = 40;
const MAX_BYTES: usize = 256 * 1024 * 1024;

#[derive(Default)]
pub struct History {
    past: VecDeque<Scene>,
    future: VecDeque<Scene>,
    current: u64,
    saved: u64,
    serial: u64,
}

struct Scene {
    revision: u64,
    width: u32,
    height: u32,
    dpi: (f64, f64),
    rotation: i32,
    pixels: Arc<Vec<u8>>,
    annotations: Vec<Ann>,
    layers: Vec<project::Layer>,
}

impl Scene {
    fn new(app: &App) -> Self {
        Self {
            revision: app.editor.history.current,
            width: app.img_w,
            height: app.img_h,
            dpi: app.img_dpi,
            rotation: app.rot,
            pixels: app.img_px.clone(),
            annotations: app.anns.clone(),
            layers: app
                .editor
                .layers
                .iter()
                .map(|layer| project::Layer {
                    width: layer.width,
                    height: layer.height,
                    bounds: layer.bounds,
                    pixels: layer.pixels.clone(),
                    screen_bitmap: None,
                })
                .collect(),
        }
    }

    fn restore(self, app: &mut App) {
        app.editor.history.current = self.revision;
        app.dirty = self.revision != app.editor.history.saved;
        app.img_px = self.pixels;
        (app.img_w, app.img_h, app.img_dpi, app.rot) =
            (self.width, self.height, self.dpi, self.rotation);
        app.anns = self.annotations;
        app.editor.layers = self.layers;
        app.editor.selected = None;
        app.editor.selected_layer = None;
        app.editor.moving = None;
    }
}

pub fn checkpoint(app: &mut App) {
    let scene = Scene::new(app);
    let history = &mut app.editor.history;
    history.future.clear();
    history.past.push_back(scene);
    history.serial += 1;
    history.current = history.serial;
    app.dirty = true;

    while history.past.len() > MAX_STEPS
        || (history.past.len() > 1 && bytes(&history.past) > MAX_BYTES)
    {
        history.past.pop_front();
    }
}

fn bytes(history: &VecDeque<Scene>) -> usize {
    let mut images = BTreeMap::new();
    let mut annotations = 0usize;
    for scene in history {
        images.insert(Arc::as_ptr(&scene.pixels) as usize, scene.pixels.len());
        for layer in &scene.layers {
            images.insert(Arc::as_ptr(&layer.pixels) as usize, layer.pixels.len());
        }
        annotations += scene
            .annotations
            .iter()
            .map(|an| {
                std::mem::size_of::<Ann>()
                    + an.pts.len() * std::mem::size_of::<Ponto>()
                    + an.text.len()
            })
            .sum::<usize>();
    }
    annotations + images.values().sum::<usize>()
}

pub fn mark_saved(app: &mut App) {
    app.editor.history.saved = app.editor.history.current;
    app.dirty = false;
}

pub fn available(app: &App, redo: bool) -> bool {
    if redo {
        !app.editor.history.future.is_empty()
    } else {
        !app.editor.history.past.is_empty()
    }
}

pub fn change(redo: bool) {
    commit_text();
    let app = a();
    let snapshot = if redo {
        app.editor.history.future.pop_back()
    } else {
        app.editor.history.past.pop_back()
    };
    let Some(snapshot) = snapshot else { return };
    let current = Scene::new(app);
    if redo {
        app.editor.history.past.push_back(current);
    } else {
        app.editor.history.future.push_back(current);
    }
    snapshot.restore(app);
    if !a().pdf {
        reset_image_page();
    }
    clamp_scroll();
    invalidate();
}
