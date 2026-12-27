use std::ops::{Add, AddAssign, Deref, Index};
pub trait Run {
    fn run(&self) -> i32;
    fn twice(&self) -> i32 {
        self.run() * 2
    }
}
pub struct Fast {
    pub speed: i32,
}
impl Run for Fast {
    fn run(&self) -> i32 {
        self.speed
    }
}
#[derive(Clone, Copy, PartialEq)]
pub struct Money(pub i32);
impl Add for Money {
    type Output = Money;
    fn add(self, other: Money) -> Money {
        Money(self.0 + other.0)
    }
}
impl AddAssign for Money {
    fn add_assign(&mut self, other: Money) {
        *self = joined(*self, other);
    }
}
fn joined(a: Money, b: Money) -> Money {
    a + b
}
pub struct Bag(Vec<i32>);
impl Index<usize> for Bag {
    type Output = i32;
    fn index(&self, at: usize) -> &i32 {
        &self.0[at]
    }
}
impl Deref for Bag {
    type Target = Vec<i32>;
    fn deref(&self) -> &Vec<i32> {
        &self.0
    }
}
impl Drop for Bag {
    fn drop(&mut self) {
        note("gone");
    }
}
impl IntoIterator for Fast {
    type Item = i32;
    type IntoIter = std::vec::IntoIter<i32>;
    fn into_iter(self) -> Self::IntoIter {
        vec![self.speed].into_iter()
    }
}
fn note(text: &str) {
    println!("{text}");
}
macro_rules! say {
    ($text:expr) => {
        note($text)
    };
}
fn generic<T: Run>(it: &T) -> i32 {
    it.run()
}
fn pick(f: fn(i32) -> i32) -> i32 {
    f(1)
}
fn one(i: i32) -> i32 {
    i
}
impl Fast {
    pub const TOP: i32 = 9;
    pub fn fresh() -> Self {
        Self { speed: Self::TOP }
    }
}
pub fn operators() -> i32 {
    let mut money = Money(1) + Money(2);
    money += Money(3);
    let bag = Bag(vec![1]);
    if money == Money(6) { bag[0] } else { bag.len() as i32 }
}
pub fn traits(it: &dyn Run) -> i32 {
    let fast = Fast::fresh();
    it.run() + fast.twice() + Run::twice(&fast) + generic(&fast)
}
pub fn values() -> i32 {
    let all: Vec<i32> = vec![1, 2].into_iter().map(one).collect();
    let by = |x| one(x);
    pick(one) + pick(|x| one(x)) + by(2) + all[0]
}
pub fn hidden() {
    say!("hello");
    for x in Fast::fresh() {
        note(&x.to_string());
    }
    fn inner() {
        note("in");
    }
    inner();
}
pub async fn later() {
    wait().await;
}
async fn wait() {
    note("waited");
}
