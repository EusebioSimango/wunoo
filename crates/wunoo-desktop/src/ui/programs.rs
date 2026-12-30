//! The list of this computer's programs, from which one picks those that other devices may start.

use std::collections::HashSet;

use slint::{ModelNotify, ModelTracker};

use super::*;
use crate::system::programs::{self, Program};

#[derive(Default)]
pub(super) struct Programs {
    all: Rc<Vec<Program>>,
    looks: Rc<RefCell<HashMap<usize, Image>>>,
    chosen: Rc<RefCell<HashSet<String>>>,
    list: Option<Rc<List>>,
}

/// Those that fit what somebody looks for. A picture is only read once it is to be seen.
struct List {
    all: Rc<Vec<Program>>,
    fits: Vec<usize>,
    looks: Rc<RefCell<HashMap<usize, Image>>>,
    chosen: Rc<RefCell<HashSet<String>>>,
    news: ModelNotify,
}

impl Model for List {
    type Data = ProgramRow;

    fn row_count(&self) -> usize {
        self.fits.len()
    }

    fn row_data(&self, row: usize) -> Option<ProgramRow> {
        let i = *self.fits.get(row)?;
        let p = &self.all[i];
        let look = || {
            let l = p.look()?;
            Some(Image::from_rgba8(SharedPixelBuffer::clone_from_slice(&l, l.width(), l.height())))
        };
        Some(ProgramRow {
            id: (&p.id).into(),
            title: (&p.name).into(),
            detail: SharedString::new(),
            picture: self.looks.borrow_mut().entry(i).or_insert_with(|| look().unwrap_or_default()).clone(),
            on: self.chosen.borrow().contains(&p.id),
        })
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.news
    }
}

impl Programs {
    /// Those that others may start now.
    pub(super) fn choose(&mut self, ids: impl Iterator<Item = String>) {
        *self.chosen.borrow_mut() = ids.collect();
        if let Some(l) = &self.list {
            (0..l.fits.len()).for_each(|i| l.news.row_changed(i));
        }
    }

    fn find(&mut self, api: &Api, text: &str) {
        let text = text.trim().to_lowercase();
        let fits = |p: &Program| p.name.to_lowercase().contains(&text) || p.id.to_lowercase().contains(&text);
        let list = Rc::new(List {
            all: self.all.clone(),
            fits: (0..self.all.len()).filter(|i| fits(&self.all[*i])).collect(),
            looks: self.looks.clone(),
            chosen: self.chosen.clone(),
            news: ModelNotify::default(),
        });
        api.set_programs(list.clone().into());
        self.list = Some(list);
    }
}

pub(super) fn wire(win: &MainWindow) {
    let api = win.global::<Api>();
    let w = win.as_weak();
    api.on_look_for_programs(move || {
        let w = w.clone();
        // There may be hundreds.
        std::thread::spawn(move || {
            let all = programs::all();
            let _ = w.upgrade_in_event_loop(move |w| {
                SCREEN.with_borrow_mut(|s| {
                    s.programs.all = Rc::new(all);
                    s.programs.looks = Rc::default();
                    s.programs.find(&w.global::<Api>(), "");
                })
            });
        });
    });
    let w = win.as_weak();
    api.on_find_program(move |text| {
        let Some(w) = w.upgrade() else { return };
        SCREEN.with_borrow_mut(|s| s.programs.find(&w.global::<Api>(), &text));
    });
}
