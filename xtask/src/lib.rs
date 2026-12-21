use std::env;
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::Duration;

use rcbs::{ListContext, TextContext, VarWrites};
use serde_json::json;

mod host;

pub use host::{Host, Module};

pub const USER: &str = "Alice";
pub const CHAR: &str = "Seraphina";
pub const TEMPLATE_VARS: &str = "t=tv\nd=tmpl";
pub const DEFAULT_VARS: &str = "d=dv\nx=1=2\n=e\nd=second\nn=5";
pub const GLOBAL_VARS: &[(&str, &str)] = &[("g", "gv"), ("toggle_t", "1")];
pub const PERSONALITY: &str = "p {{user}}";
pub const DESCRIPTION: &str = "d {{char}}";
pub const SCENARIO: &str = "s::1";
pub const EXAMPLE_MSG: &str = "e}}";
pub const FIRST_MSG: &str = "hi {{user}}";
pub const MAIN_PROMPT: &str = "m {{getvar::n}}";
pub const GLOBAL_NOTE: &str = "{{#if 1}}n{{/if}}";
pub const AUTHOR_NOTE: &str = "a{{getglobalvar::toString}}b";
pub const MESSAGES: &[(&str, &str)] = &[
	("user", "hi {{char}}"),
	("char", "{{#if 1}}ok{{/if}} {{jb}}"),
	("user", "x::y {{lastmessageid}}"),
];
pub const MAIN_MODEL: &str = "";
pub const AUX_MODEL: &str = "";
pub const MAX_CONTEXT: u32 = 4000;
pub const EMOTIONS: &[&str] = &["smile", "cry"];
const SCREEN: (u32, u32) = (1024, 768); // happy-dom's default window

// same user, char and variables as the worker
pub fn context() -> Host {
	let mut host = Host::default();
	let texts = [
		(TextContext::UserName, USER),
		(TextContext::Persona, ""),
		(TextContext::CharName, CHAR),
		(TextContext::CharId, ""),
		(TextContext::Personality, PERSONALITY),
		(TextContext::Description, DESCRIPTION),
		(TextContext::Scenario, SCENARIO),
		(TextContext::ExampleMsg, EXAMPLE_MSG),
		(TextContext::ChatId, ""),
		(TextContext::AuthorNote, AUTHOR_NOTE),
		(TextContext::Greeting, FIRST_MSG),
		(TextContext::GreetingIndex, "-1"),
		(TextContext::MainPrompt, MAIN_PROMPT),
		(TextContext::GlobalNote, GLOBAL_NOTE),
		// what the worker reports: mocked appVer, happy-dom, no model info
		(TextContext::Version, "1234.5.67"),
		(TextContext::Platform, "web"),
		(TextContext::BrowserLanguage, "en-US"),
		(TextContext::ModelFullName, "Unknown"),
		(TextContext::ModelShortName, "Unknown"),
		(TextContext::ModelInternalId, ""),
		(TextContext::MainModel, MAIN_MODEL),
		(TextContext::AuxModel, AUX_MODEL),
		(TextContext::ModelFormat, "0"),
		(TextContext::ModelProvider, "4"),
		(TextContext::ModelTokenizer, "0"),
	];
	for (key, value) in texts {
		host.set_text(key, value);
	}
	host.set_text(TextContext::ScreenWidth, &SCREEN.0.to_string());
	host.set_text(TextContext::ScreenHeight, &SCREEN.1.to_string());
	host.set_text(TextContext::MaxContext, &MAX_CONTEXT.to_string());
	host.set_list(ListContext::Emotions, EMOTIONS);
	let messages: Vec<String> =
		MESSAGES.iter().map(|&(role, data)| message(role, data).to_string()).collect();
	host.set_list(
		ListContext::Messages,
		&messages.iter().map(String::as_str).collect::<Vec<_>>(),
	);
	host.set_list(
		ListContext::MessageTexts,
		&MESSAGES.iter().map(|m| m.1).collect::<Vec<_>>(),
	);
	host.set_list(
		ListContext::MessageRoles,
		&MESSAGES.iter().map(|m| m.0).collect::<Vec<_>>(),
	);
	host.msg_times = vec![None; MESSAGES.len()];
	let empty = [
		ListContext::Displays,
		ListContext::CharLorebooks,
		ListContext::ChatLorebooks,
		ListContext::ModuleLorebooks,
	];
	for key in empty {
		host.set_list(key, &[]);
	}
	for line in [DEFAULT_VARS, TEMPLATE_VARS].iter().flat_map(|vars| vars.split('\n')) {
		let mut parts = line.split('=');
		if let (Some(key), Some(value)) = (parts.next(), parts.next())
			&& !key.is_empty()
			&& !value.is_empty()
		{
			host.default_vars.entry(key.into()).or_insert_with(|| value.into());
		}
	}
	host.global_vars = GLOBAL_VARS.iter().map(|&(k, v)| (k.into(), v.into())).collect();
	host
}

fn message(role: &str, data: &str) -> serde_json::Value {
	json!({ "role": role, "data": data })
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Mode {
	pub var_writes: VarWrites,
	pub deterministic: bool,
	pub visualize: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Utf16(pub Vec<u16>);

impl Utf16 {
	pub fn to_string_lossy(&self) -> String {
		String::from_utf16_lossy(&self.0)
	}

	fn from_json(json: &str) -> Option<Self> {
		let mut units = Vec::with_capacity(json.len());
		let mut chars = json.strip_prefix('"')?.strip_suffix('"')?.chars();
		while let Some(c) = chars.next() {
			let c = match c {
				'\\' => match chars.next()? {
					'b' => '\u{8}',
					'f' => '\u{C}',
					'n' => '\n',
					'r' => '\r',
					't' => '\t',
					'u' => {
						let hex: String = chars.by_ref().take(4).collect();
						units.push(u16::from_str_radix(&hex, 16).ok()?);
						continue;
					}
					c => c,
				},
				c => c,
			};
			units.extend(c.encode_utf16(&mut [0; 2]).iter());
		}
		Some(Self(units))
	}
}

const PNPM: &str = "pnpm@11.28.10";
const REPO: &str = "https://github.com/kwaroran/RisuAI.git";
const COMMIT_HASH: &str = "7be37f64fce428868559963db3e966ade1808f1c";
const WORKER_FILE: &str = "rcbs-worker.mjs";
const WORKER_JS: &str = include_str!("../worker.mjs");

pub fn install() -> io::Result<PathBuf> {
	let target = env::var_os("CARGO_TARGET_DIR").map_or_else(
		|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../target"),
		PathBuf::from,
	);
	let risuai = target.join("risuai");
	checkout(&risuai)?;
	resolve_deps(&risuai)?;
	let worker = risuai.join(WORKER_FILE);
	fs::write(&worker, WORKER_JS)?;
	Ok(worker)
}

fn checkout(dir: &Path) -> io::Result<()> {
	// CI cache keeps dirs, drops files: start over
	if !dir.join(".git/HEAD").exists() {
		if dir.exists() {
			fs::remove_dir_all(dir)?;
		}
		fs::create_dir_all(dir)?;
		exec(git(dir).args(["init", "--quiet"]))?;
		exec(git(dir).args(["remote", "add", "origin", REPO]))?;
	}
	let head = output(git(dir).args(["rev-parse", "--verify", "--quiet", "HEAD"])).ok();
	if head.as_deref() != Some(COMMIT_HASH) {
		exec(git(dir).args(["fetch", "--quiet", "--depth", "1", "origin", COMMIT_HASH]))?;
		exec(git(dir).args(["checkout", "--quiet", "--detach", COMMIT_HASH]))?;
	}
	Ok(())
}

fn resolve_deps(dir: &Path) -> io::Result<()> {
	let lockfile = output(git(dir).args(["hash-object", "pnpm-lock.yaml"]))?;
	let stamp_path = dir.join("node_modules/.rcbs-install-stamp");
	let stamp = format!("{COMMIT_HASH}\n{lockfile}\n");
	if fs::read_to_string(&stamp_path).is_ok_and(|old| old == stamp) {
		return Ok(());
	}
	exec(npx(dir).args([PNPM, "install", "--frozen-lockfile", "--ignore-scripts"]))?;
	fs::write(&stamp_path, stamp)
}

fn git(dir: &Path) -> Command {
	let mut command = Command::new("git");
	command.current_dir(dir);
	command
}

fn npx(dir: &Path) -> Command {
	let mut command = Command::new("npx");
	command.arg("--yes").current_dir(dir);
	command
}

fn exec(command: &mut Command) -> io::Result<()> {
	let status = command.stdout(io::stderr()).status()?;
	if status.success() {
		Ok(())
	} else {
		Err(io::Error::other(format!("`{}` failed with {status}", describe(command))))
	}
}

fn output(command: &mut Command) -> io::Result<String> {
	let output = command.output()?;
	if output.status.success() {
		Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
	} else {
		Err(io::Error::other(format!(
			"`{}` failed with {}",
			describe(command),
			output.status
		)))
	}
}

fn describe(command: &Command) -> String {
	let args = command.get_args().map(|arg| arg.to_string_lossy());
	std::iter::once(command.get_program().to_string_lossy())
		.chain(args)
		.collect::<Vec<_>>()
		.join(" ")
}

pub struct Worker {
	child: Child,
	stdin: ChildStdin,
	stdout: BufReader<ChildStdout>,
}

impl Worker {
	pub fn spawn() -> io::Result<Self> {
		let script = install()?;
		let globals: serde_json::Map<_, _> =
			GLOBAL_VARS.iter().map(|&(k, v)| (k.to_owned(), json!(v))).collect();
		let character = json!({
			"personality": PERSONALITY,
			"desc": DESCRIPTION,
			"scenario": SCENARIO,
			"exampleMessage": EXAMPLE_MSG,
			"firstMessage": FIRST_MSG,
			"alternateGreetings": [],
			"chats": [{
				"message": MESSAGES.iter().map(|&(role, data)| message(role, data)).collect::<Vec<_>>(),
				"scriptstate": {},
				"fmIndex": -1,
				"note": AUTHOR_NOTE,
			}],
			"emotionImages": EMOTIONS.iter().map(|e| [*e, ""]).collect::<Vec<_>>(),
		});
		let db = json!({
			"mainPrompt": MAIN_PROMPT,
			"globalNote": GLOBAL_NOTE,
			"aiModel": MAIN_MODEL,
			"subModel": AUX_MODEL,
			"maxContext": MAX_CONTEXT,
		});
		let mut child = Command::new("node")
			.arg("--disable-warning=ExperimentalWarning")
			.arg(&script)
			.current_dir(script.parent().expect("worker script is in the checkout"))
			.env("RCBS_USER", USER)
			.env("RCBS_CHAR", CHAR)
			.env("RCBS_DEFAULT_VARS", DEFAULT_VARS)
			.env("RCBS_TEMPLATE_VARS", TEMPLATE_VARS)
			.env("RCBS_GLOBAL_VARS", serde_json::Value::Object(globals).to_string())
			.env("RCBS_CHARACTER", character.to_string())
			.env("RCBS_DB", db.to_string())
			.stdin(Stdio::piped())
			.stdout(Stdio::piped())
			.spawn()?;
		let stdin = child.stdin.take().expect("piped stdin");
		let stdout = BufReader::new(child.stdout.take().expect("piped stdout"));
		let mut worker = Self { child, stdin, stdout };
		match worker.reply()?.as_str() {
			"ready" => Ok(worker),
			reply => Err(io::Error::other(format!("unexpected worker reply: {reply}"))),
		}
	}

	pub fn render(&mut self, source: &str, mode: Mode) -> io::Result<Utf16> {
		let arg = json!({
			"runVar": mode.var_writes == VarWrites::Apply,
			"rmVar": mode.var_writes == VarWrites::Strip,
			"tokenizeAccurate": mode.deterministic,
			"visualize": mode.visualize,
		});
		self.send(&json!(["render", source, arg]))?;
		let reply = self.reply()?;
		Utf16::from_json(&reply)
			.ok_or_else(|| io::Error::other(format!("not a JSON string: {reply}")))
	}

	pub fn time(&mut self, source: &str, iters: u64) -> io::Result<Duration> {
		self.send(&json!(["time", source, iters]))?;
		self.reply()?.parse().map(Duration::from_nanos).map_err(io::Error::other)
	}

	fn send(&mut self, request: &serde_json::Value) -> io::Result<()> {
		let line = request
			.to_string()
			.replace('\u{2028}', "\\u2028")
			.replace('\u{2029}', "\\u2029");
		writeln!(self.stdin, "{line}")
	}

	fn reply(&mut self) -> io::Result<String> {
		let mut line = String::new();
		loop {
			line.clear();
			if self.stdout.read_line(&mut line)? == 0 {
				return Err(io::Error::other("worker exited"));
			}
			if let Some(reply) = line.trim_end().strip_prefix("rcbs:") {
				return Ok(reply.to_owned());
			}
		}
	}
}

impl Drop for Worker {
	fn drop(&mut self) {
		let _ = self.child.kill();
		let _ = self.child.wait();
	}
}
