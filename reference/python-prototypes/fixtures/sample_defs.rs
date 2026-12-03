pub struct Point {
    pub x: i32,
    pub y: i32,
}

pub enum Shape {
    Circle,
    Square,
}

pub trait Drawable {
    fn draw(&self);
}

const MAX_SIZE: usize = 100;
static mut COUNTER: i32 = 0;

impl Point {
    pub fn new(x: i32, y: i32) -> Self {
        let origin = Point { x: 0, y: 0 };
        let _ = origin;
        Point { x, y }
    }
}

pub async fn load(path: &str) -> String {
    let data = std::fs::read_to_string(path).unwrap();
    data
}

fn helper() {
    let (a, b) = (1, 2);
    let _ = (a, b);
}
