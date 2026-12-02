mod render;
mod sim;
mod vec2;

use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::time::{Duration, Instant};

struct Args {
    steps: usize,
    dt: f64,
    frame_every: usize,
    animate: bool,
    csv: Option<String>,
}

fn parse_args() -> Args {
    let mut a = Args { steps: 40_000, dt: 0.0005, frame_every: 400, animate: false, csv: None };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut val = || it.next().unwrap_or_else(|| { eprintln!("missing value for {arg}"); std::process::exit(2) });
        match arg.as_str() {
            "--steps" => a.steps = val().parse().expect("--steps <usize>"),
            "--dt" => a.dt = val().parse().expect("--dt <f64>"),
            "--frame-every" => a.frame_every = val().parse().expect("--frame-every <usize>"),
            "--animate" => a.animate = true,
            "--csv" => a.csv = Some(val()),
            "-h" | "--help" => {
                println!("Usage: rust-sim-demo [--steps N] [--dt DT] [--frame-every K] [--animate] [--csv out.csv]");
                std::process::exit(0);
            }
            other => { eprintln!("unknown argument: {other}"); std::process::exit(2) }
        }
    }
    a
}

fn main() -> io::Result<()> {
    let args = parse_args();
    let mut world = sim::solar_system();
    let e0 = world.total_energy();

    let mut csv = match &args.csv {
        Some(path) => {
            let mut f = BufWriter::new(File::create(path)?);
            write!(f, "t")?;
            for b in &world.bodies {
                write!(f, ",{0}_x,{0}_y", b.name)?;
            }
            writeln!(f, ",energy")?;
            Some(f)
        }
        None => None,
    };

    let stdout = io::stdout();
    let mut out = stdout.lock();
    writeln!(out, "N-body simulation: {} bodies, {} steps, dt = {}", world.bodies.len(), args.steps, args.dt)?;
    writeln!(out, "Platform: {} / {}", std::env::consts::OS, std::env::consts::ARCH)?;

    let start = Instant::now();
    for step in 0..=args.steps {
        if step % args.frame_every == 0 {
            if let Some(f) = csv.as_mut() {
                write!(f, "{:.6}", world.time)?;
                for b in &world.bodies {
                    write!(f, ",{:.6},{:.6}", b.pos.x, b.pos.y)?;
                }
                writeln!(f, ",{:.9}", world.total_energy())?;
            }
            if args.animate {
                write!(out, "\x1b[2J\x1b[H")?; // clear screen
                write!(out, "{}", render::ascii_frame(&world, 72, 30, 30.0))?;
                writeln!(out, "t = {:8.3}   dE/E0 = {:+.3e}", world.time, (world.total_energy() - e0) / e0)?;
                out.flush()?;
                std::thread::sleep(Duration::from_millis(30));
            }
        }
        if step < args.steps {
            world.step(args.dt);
        }
    }
    let elapsed = start.elapsed();

    if !args.animate {
        write!(out, "{}", render::ascii_frame(&world, 72, 30, 30.0))?;
    }
    let e1 = world.total_energy();
    writeln!(out, "\nFinal state at t = {:.3}:", world.time)?;
    for b in &world.bodies {
        writeln!(out, "  {:<8} r = {:7.3}  pos = ({:8.3}, {:8.3})", b.name, b.pos.norm(), b.pos.x, b.pos.y)?;
    }
    writeln!(out, "Energy: E0 = {e0:.6}, E1 = {e1:.6}, relative drift = {:.3e}", ((e1 - e0) / e0).abs())?;
    writeln!(out, "Total momentum: |p| = {:.3e}", world.momentum().norm())?;
    writeln!(out, "Elapsed: {:.2?} ({:.0} steps/s)", elapsed, args.steps as f64 / elapsed.as_secs_f64())?;
    if let Some(mut f) = csv {
        f.flush()?;
        writeln!(out, "Trajectory written to {}", args.csv.unwrap())?;
    }
    Ok(())
}
