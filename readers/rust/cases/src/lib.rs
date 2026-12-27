pub mod calls;

pub fn over_there() -> i32 {
    member::far()
}

#[cfg(unix)]
pub fn only_unix() {}
#[cfg(windows)]
pub fn only_windows() {}

#[cfg(test)]
mod tests {
    #[test]
    fn works() {
        assert_eq!(super::over_there(), 1);
    }
}
