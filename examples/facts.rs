//! For trials: facts take STORE FILE... | facts ask STORE ROOT NAME...
use forma::facts::{Base, Both, Facts, Graph, Language, Places, Reader, Readers, Trees, store::Store};
use std::{fs::File, io::BufReader, path::Path, time::Duration, time::Instant};

const PATIENCE: Duration = Duration::from_secs(20);

fn cpp(program: &str, database: &str) -> Reader {
    Reader {
        language: Language::Cpp,
        program: program.into(),
        database: Some(database.into()),
        arguments: Vec::new(),
        environment: Vec::new(),
    }
}

fn main() -> anyhow::Result<()> {
    let words: Vec<String> = std::env::args().collect();
    let start = Instant::now();
    if words[1] == "trees" {
        // facts trees ROOT FOLDER READER DATABASE AT_ONCE: answers each line "file first last", the file by its full path.
        let base = Base {
            root: words[2].as_str().into(),
            folder: words[3].as_str().into(),
            readers: vec![cpp(&words[4], &words[5])],
            names: None,
            at_once: words[6].parse()?,
            folders: Vec::new(),
            patience: PATIENCE,
        };
        let trees = Trees::new(base)?;
        for line in std::io::stdin().lines() {
            let line = line?;
            let asked: Vec<&str> = line.split(' ').collect();
            let start = Instant::now();
            let file = Path::new(asked[0]);
            let facts = trees.of(file)?;
            let (first, last) = (asked[1].parse()?, asked[2].parse()?);
            let answer = facts.and_then(|facts| facts.answer(file, first, last, trees.until()));
            println!("[{:.1?}]\n{}\n.", start.elapsed(), answer.unwrap_or("nothing".into()));
        }
        return Ok(());
    }
    if words[1] == "live" {
        // facts live STORE ROOT READER DATABASE FOLDER AT_ONCE: answers each line "file first last" of its input.
        let readers = Readers {
            all: vec![cpp(&words[4], &words[5])],
            names: None,
            before: None,
            folder: words[6].as_str().into(),
            built: words[3].as_str().into(),
            places: Places::new(words[7].parse()?),
        };
        let facts = Facts::open(Path::new(&words[2]), Path::new(&words[3]), Some(readers))?;
        println!("open in {:.1?}\n.", start.elapsed());
        for line in std::io::stdin().lines() {
            let line = line?;
            let asked: Vec<&str> = line.split(' ').collect();
            let start = Instant::now();
            let answer =
                facts.answer(Path::new(asked[0]), asked[1].parse()?, asked[2].parse()?, start + PATIENCE);
            println!("[{:.1?}]\n{}\n.", start.elapsed(), answer.unwrap_or("nothing".into()));
        }
        return Ok(());
    }
    let mut store = Store::open(Path::new(&words[2]))?;
    if words[1] == "take" {
        let mut units = 0;
        for file in &words[3..] {
            units += store.take(BufReader::with_capacity(1 << 20, File::open(file)?))?;
        }
        println!("{units} units in {:.1?}", start.elapsed());
        return Ok(());
    }
    let graph = Graph::load(&store, Path::new(&words[3]), Path::new(&words[3]))?;
    println!("{:?} functions and places, loaded in {:.1?}", graph.size(), start.elapsed());
    if words.get(4).is_some_and(|word| word == "diff") {
        let asked = Instant::now();
        let answer = graph.untouched(&std::io::read_to_string(std::io::stdin())?, &Both::default());
        println!("[{:.2?}]\n{answer}", asked.elapsed());
        return Ok(());
    }
    for name in &words[4..] {
        for id in graph.named(name) {
            let asked = Instant::now();
            let answer = graph.answer(id);
            println!(
                "\n== {} [{:.2?}, {} characters]\n{answer}",
                graph.short(id),
                asked.elapsed(),
                answer.len()
            );
        }
    }
    Ok(())
}
