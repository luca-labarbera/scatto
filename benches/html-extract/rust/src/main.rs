use std::{env, fs, process, time::Instant};

const SELECTOR: &str = "article.is-latest-news h3 a[href]";

fn run(path: &str) -> Result<(), Box<dyn std::error::Error>> {
    let source = fs::read_to_string(path)?;
    let mut output = Vec::new();
    let started = Instant::now();
    for _ in 0..20 {
        let snapshot = scatto_html::snapshot::parse(&source)?;
        let view =
            scatto_html::snapshot::DocumentView::from_bytes(&snapshot).ok_or("invalid snapshot")?;
        let nodes = view.select(SELECTOR)?;
        output = Vec::new();
        for node in nodes {
            output.push(
                view.attribute(node, "href")
                    .unwrap_or("missing-href")
                    .to_owned(),
            );
            output.push(view.text(node)?);
        }
    }
    let elapsed_ms = started.elapsed().as_secs_f64() * 1_000.0;
    println!("{}", output.len() / 2);
    for line in output {
        println!("{line}");
    }
    println!("{elapsed_ms:.6}");
    Ok(())
}

fn main() {
    let Some(path) = env::args().nth(1) else {
        eprintln!("usage: html-extract-bench PAGE.html");
        process::exit(2);
    };
    if let Err(error) = run(&path) {
        eprintln!("{error}");
        process::exit(1);
    }
}
