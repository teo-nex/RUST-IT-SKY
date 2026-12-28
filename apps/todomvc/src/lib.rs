#![forbid(unsafe_code)]
pub mod bulk;
pub mod footer;
pub mod route;
pub mod write;

pub type Item = (u64, String, bool);
pub type Footer = (String, bool, bool, bool);

#[derive(Default)]
pub struct Tasks {
    pub items: Vec<Item>,
    next_id: u64,
    pub hash: String,
}
impl Tasks {
    pub fn add(&mut self, text: &str) -> bool {
        let n = self.items.len();
        write::save(&mut self.items, self.next_id + 1, text, true);
        if self.items.len() > n {
            self.next_id += 1;
            true
        } else {
            false
        }
    }
    pub fn edit(&mut self, id: u64, text: &str) {
        write::save(&mut self.items, id, text, false);
    }
    pub fn remove(&mut self, id: u64) {
        self.items.retain(|v| v.0 != id);
    }
    pub fn toggle(&mut self, id: Option<u64>, done: bool) {
        bulk::set(&mut self.items, id, done);
    }
    pub fn clear(&mut self) {
        bulk::clear(&mut self.items);
    }
    pub fn visible(&self) -> Vec<u64> {
        route::visible(&self.items, &self.hash)
    }
    pub fn stats(&self) -> Footer {
        footer::stats(&self.items)
    }
}
