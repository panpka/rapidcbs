use std::env;
use std::fs;
use std::hint::black_box;
use std::path::Path;
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

use rcbs::{CompatFlags, JsStr, Options, VarWrites};
use xtask::{Host, Mode, Worker, context};

type Result<T = ()> = std::result::Result<T, String>;

#[allow(clippy::inconsistent_digit_grouping)]
const TOKENS: usize = 2023_4_12; // Birth date!
const CORPUS: &str = "xtask/corpus";
const SCALED: &[(&str, usize)] = &[
	("json", 2_349),
	("plain95", 2_438),
	("plain99", 2_352),
	("plain999", 2_335),
	("plainonly", 2_331),
	("when", 2_471),
];
const SAMPLES: u32 = 10;
const WARM_UP: Duration = Duration::from_secs(1);
const MEASURE: Duration = Duration::from_secs(2);
const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/..");
const HELP: &str = "\
Usage: cargo xtask <task>

Tasks:
	fmt      Format all code
	lint     Run clippy with warnings denied
	test     Run all tests
	msrv     Check the library with `rust-version`
	ci       Check formatting, lint, test, and msrv (what CI runs)
	run FILE Render a CBS file
	fuzz [S] Fuzz against the original risuChatParser for S seconds (nightly)
	miri     Run library tests under Miri (nightly)
	bench    Benchmark against the original risuChatParser
	help     Show this message
";

fn main() -> ExitCode {
	let task = env::args().nth(1);
	let result = match task.as_deref() {
		Some("fmt") => fmt(),
		Some("lint") => lint(),
		Some("test") => test(),
		Some("msrv") => msrv(),
		Some("ci") => ci(),
		Some("run") => env::args().nth(2).ok_or("missing FILE".into()).and_then(run),
		Some("fuzz") => fuzz(env::args().nth(2)),
		Some("miri") => miri(env::args().skip(2)),
		Some("bench") => bench(),
		None | Some("help" | "-h" | "--help") => {
			print!("{HELP}");
			Ok(())
		}
		Some(other) => Err(format!("unknown task `{other}`\n\n{HELP}")),
	};
	match result {
		Ok(()) => ExitCode::SUCCESS,
		Err(e) => {
			eprintln!("error: {e}");
			ExitCode::FAILURE
		}
	}
}

fn exec(program: &str, args: &[&str]) -> Result {
	let command = format!("{program} {}", args.join(" "));
	let status = Command::new(program)
		.args(args)
		.current_dir(ROOT)
		.status()
		.map_err(|e| format!("run `{command}`: {e}"))?;
	if status.success() {
		Ok(())
	} else {
		Err(format!("`{command}` failed with {status}"))
	}
}

fn cargo(args: &[&str]) -> Result {
	exec(&env::var("CARGO").unwrap_or_else(|_| "cargo".into()), args)
}

fn fmt() -> Result {
	cargo(&["fmt", "--all"])
}

fn lint() -> Result {
	cargo(&["clippy", "--workspace", "--all-targets", "--", "-D", "warnings"])
}

fn test() -> Result {
	cargo(&["test", "--workspace"])?;
	let corpus = corpus()?;
	let mut worker = Worker::spawn().map_err(|e| format!("spawn worker: {e}"))?;
	let modes = [
		("", Mode::default()),
		(" (runVar)", Mode { var_writes: VarWrites::Apply, ..Mode::default() }),
		(" (rmVar)", Mode { var_writes: VarWrites::Strip, ..Mode::default() }),
		(
			" (visualize)",
			Mode { var_writes: VarWrites::Strip, visualize: true, ..Mode::default() },
		),
		(" (deterministic)", Mode { deterministic: true, ..Mode::default() }),
	];
	let mut failures = Vec::new();
	for (name, source) in &corpus {
		for (label, mode) in modes {
			let options = Options {
				var_writes: mode.var_writes,
				visualize: mode.visualize,
				deterministic: mode.deterministic,
				compat: CompatFlags::COMPAT,
				..Default::default()
			};
			let actual: Vec<u16> =
				rcbs::render(JsStr::from_str(source), &options, &mut context())
					.map_err(|e| format!("render {name}{label}: {e}"))?
					.code_units()
					.collect();
			let expected = worker
				.render(source, mode)
				.map_err(|e| format!("risuChatParser {name}{label}: {e}"))?
				.0;
			if actual != expected {
				failures.push(describe(&format!("{name}{label}"), &actual, &expected));
			}
		}
	}
	if !failures.is_empty() {
		return Err(format!(
			"{} of {} corpus cases differ from risuChatParser:\n  {}",
			failures.len(),
			corpus.len() * modes.len(),
			failures.join("\n  "),
		));
	}
	eprintln!("corpus: {} files match risuChatParser", corpus.len());
	Ok(())
}

fn msrv() -> Result {
	let path = Path::new(ROOT).join("Cargo.toml");
	let manifest =
		fs::read_to_string(&path).map_err(|e| format!("read Cargo.toml: {e}"))?;
	let version = manifest
		.lines()
		.find_map(|line| line.strip_prefix("rust-version = "))
		.map(|v| v.trim_matches('"'))
		.ok_or("no `rust-version` in Cargo.toml")?;
	exec("rustup", &["toolchain", "install", version, "--profile", "minimal"])?;
	// rustup proxy, not `$CARGO`: it reads `+version`
	exec("cargo", &[&format!("+{version}"), "check", "--package", "pka-rapidcbs"])
}

fn ci() -> Result {
	fmt().and_then(|_| lint()).and_then(|_| test()).and_then(|_| msrv())
}

fn run(path: String) -> Result {
	let source = fs::read_to_string(&path).map_err(|e| format!("read {path}: {e}"))?;
	let js_source = JsStr::from_str(&source);
	let output = rcbs::render(js_source, &Options::default(), &mut Host::default())
		.map_err(|e| format!("render {path}: {e}"))?;
	println!("{}", output.to_string_lossy());
	Ok(())
}

fn fuzz(secs: Option<String>) -> Result {
	let mut args = vec![
		"+nightly",
		"fuzz",
		"run",
		"--sanitizer=none",
		"differential",
		"--",
		"-max_len=2048",
		"-timeout=10",
	];
	let time;
	if let Some(secs) = secs {
		let secs: u64 = secs.parse().map_err(|_| format!("invalid seconds `{secs}`"))?;
		time = format!("-max_total_time={secs}");
		args.push(&time);
	}
	// `+nightly` needs the rustup proxy, not `$CARGO`
	exec("cargo", &args)
}

fn miri(extra: impl Iterator<Item = String>) -> Result {
	let mut args: Vec<String> = Vec::new();
	let nightly = env::var("RUSTUP_TOOLCHAIN").is_ok_and(|t| t.starts_with("nightly"));
	if !nightly {
		args.push("+nightly".into());
	}
	args.extend(["miri", "test", "--package", "pka-rapidcbs"].map(String::from));
	args.extend(extra);
	let refs: Vec<&str> = args.iter().map(String::as_str).collect();
	exec("cargo", &refs)
}

fn bench() -> Result {
	if cfg!(debug_assertions) {
		return cargo(&[
			"run",
			"--quiet",
			"--release",
			"--package",
			"xtask",
			"--",
			"bench",
		]);
	}
	let corpus = corpus()?;
	let options = Options { compat: CompatFlags::COMPAT, ..Default::default() };
	let duration = |ns: f64| match ns {
		ns if ns >= 1e6 => format!("{:.2} ms", ns / 1e6),
		ns if ns >= 1e3 => format!("{:.2} µs", ns / 1e3),
		ns => format!("{ns:.0} ns"),
	};
	let name_w = corpus.iter().map(|(name, _)| name.len()).max().unwrap_or(0).max(12);
	println!("{:<name_w$} {:>12} {:>12} {:>9}", "template", "rcbs", "risu", "speedup");
	for (name, text) in corpus {
		let copies = SCALED
			.iter()
			.find(|(scaled, _)| *scaled == name)
			.map_or(1, |&(_, tokens)| TOKENS.div_ceil(tokens));
		let source = text.repeat(copies);
		let js_source = JsStr::from_str(&source);
		let mut ctx = context();
		let rcbs_ns = measure(|iters| {
			let start = Instant::now();
			for _ in 0..iters {
				let output = rcbs::render(black_box(js_source), &options, &mut ctx)
					.map_err(|e| format!("render {name}: {e}"))?;
				black_box(output);
			}
			Ok(start.elapsed())
		})?;
		// fresh worker per corpus
		let mut worker = Worker::spawn().map_err(|e| format!("spawn worker: {e}"))?;
		let risu_ns = measure(|iters| {
			worker.time(&source, iters).map_err(|e| format!("risuChatParser {name}: {e}"))
		})?;
		println!(
			"{name:<name_w$} {:>12} {:>12} {:>9}",
			duration(rcbs_ns),
			duration(risu_ns),
			format!("{:.2}x", risu_ns / rcbs_ns),
		);
	}
	Ok(())
}

fn corpus() -> Result<Vec<(String, String)>> {
	let dir = Path::new(ROOT).join(CORPUS);
	let mut paths: Vec<_> = fs::read_dir(&dir)
		.map_err(|e| format!("read {}: {e}", dir.display()))?
		.filter_map(|entry| Some(entry.ok()?.path()))
		.filter(|path| path.extension().is_some_and(|ext| ext == "txt"))
		.collect();
	paths.sort();
	paths
		.into_iter()
		.map(|path| {
			let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
			let text = fs::read_to_string(&path)
				.map_err(|e| format!("read {}: {e}", path.display()))?;
			Ok((name, text))
		})
		.collect()
}

fn describe(name: &str, actual: &[u16], expected: &[u16]) -> String {
	let at = actual
		.iter()
		.zip(expected)
		.position(|(x, y)| x != y)
		.unwrap_or(actual.len().min(expected.len()));
	let window = |s: &[u16]| {
		char::decode_utf16(
			s[at.saturating_sub(40)..(at + 40).min(s.len())].iter().copied(),
		)
		.map(|c| {
			c.map_or_else(|e| format!("\\u{{{:x}}}", e.unpaired_surrogate()), String::from)
		})
		.collect::<String>()
	};
	format!(
		"{name}: differs at unit {at}\n    rcbs: {:?}\n    risu: {:?}",
		window(actual),
		window(expected)
	)
}

fn measure(mut run: impl FnMut(u64) -> Result<Duration>) -> Result<f64> {
	let (mut iters, mut done, mut spent) = (1, 0, Duration::ZERO);
	while spent < WARM_UP {
		spent += run(iters)?;
		done += iters;
		iters *= 2;
	}
	let per_iter = spent.as_secs_f64() / done as f64;
	let batch = (MEASURE.as_secs_f64() / f64::from(SAMPLES) / per_iter).max(1.0) as u64;
	let mut samples = (0..SAMPLES)
		.map(|_| run(batch).map(|time| time.as_nanos() as f64 / batch as f64))
		.collect::<Result<Vec<_>>>()?;
	samples.sort_by(f64::total_cmp);
	Ok(samples[samples.len() / 2])
}
