use std::collections::HashMap;

use crate::jsimpl::{JsStr, JsString};

pub(crate) const STACK_LIMIT_TEXT: &str = "ERROR: Call stack limit reached";
pub(crate) const RISU_STACK_LIMIT: u8 = 20;
pub(crate) const RISU_SCOPE_LIMIT: usize = 511;

const NULL: &JsStr = JsStr::from_str("null");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
	pub depth: u32,
	pub alloc: u32,
}

impl Default for Budget {
	fn default() -> Self {
		Self { depth: 10_000, alloc: 64 << 20 }
	}
}

#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompatFlags {
	pub stack_limit: bool,
	pub scope_limit: bool,
	pub eager_when: bool,
	pub eager_call: bool,
	pub leak_funcs: bool,
	pub leak_proto: bool,
	pub render_throw: bool,
	pub drop_visualize: bool,
	pub div_timestamp: bool,
}

impl CompatFlags {
	pub const PANPKA: Self = Self {
		stack_limit: false,
		scope_limit: false,
		eager_when: false,
		eager_call: false,
		leak_funcs: false,
		leak_proto: false,
		render_throw: false,
		drop_visualize: false,
		div_timestamp: false,
	};
	pub const COMPAT: Self = Self {
		stack_limit: true,
		scope_limit: true,
		eager_when: true,
		eager_call: true,
		leak_funcs: true,
		leak_proto: true,
		render_throw: true,
		drop_visualize: true,
		div_timestamp: true,
	};
}

impl Default for CompatFlags {
	fn default() -> Self {
		Self::PANPKA
	}
}

#[derive(Debug, Clone, Default)]
pub struct Options {
	pub budget: Budget,
	pub compat: CompatFlags,
	pub visualize: bool,
	pub run_var: bool,
	pub rm_var: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Context {
	pub user: UserContext,
	pub char: CharContext,
	pub chat: ChatContext,
	pub host: HostContext,
	pub llms: LLMsContext,
	pub mods: Vec<Module>,
	pub vars: Variables,
	pub jailbreak: JsString,
	pub main_prompt: JsString,
	pub global_note: JsString,
	pub trigger_id: Option<String>,
	pub rng_seed: u64,
	pub now_msec: f64,
	pub timezone: JsString,
	pub time_fmt: JsString,
	pub date_fmt: JsString,
}

impl Context {
	pub(crate) fn greeting(&self) -> Option<&JsString> {
		let at = self.chat.greeting_index.map_or(0, |alt| alt as usize + 1);
		self.char.greetings.get(at)
	}
}

#[derive(Debug, Clone, Default)]
pub struct UserContext {
	pub name: JsString,
	pub persona: JsString,
}

#[derive(Debug, Clone, Default)]
pub struct CharContext {
	pub id: JsString,
	pub name: JsString,
	pub nickname: JsString,
	pub scenario: JsString,
	pub description: JsString,
	pub personality: JsString,
	pub example_msg: JsString,
	pub greetings: Vec<JsString>,
	pub lorebooks: Vec<JsString>,
	pub emotions: Vec<JsString>,
	pub displays: Vec<JsString>,
	pub assets: Option<Vec<JsString>>,
	pub is_group: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ChatContext {
	pub id: JsString,
	pub note: JsString,
	pub msgs: Vec<Message>,
	pub lorebooks: Vec<JsString>,
	pub is_greeting: bool,
	pub greeting_index: Option<u32>,
	pub current_index: Option<u32>,
	pub current_role: Option<JsString>,
	pub default_role: Option<JsString>,
}

#[derive(Debug, Clone, Default)]
pub struct HostContext {
	pub version: JsString,
	pub platform: JsString,
	pub host_language: JsString,
	pub browser_language: JsString,
	pub screen_width: u32,
	pub screen_height: u32,
	pub max_context: u32,
	pub jailbreak_on: bool,
}

#[derive(Debug, Clone, Default)]
pub struct LLMsContext {
	pub full_name: JsString,
	pub short_name: JsString,
	pub internal_id: JsString,
	pub main_model: JsString,
	pub aux_model: JsString,
	pub format: JsString,
	pub provider: JsString,
	pub tokenizer: JsString,
	pub can_prefill: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Message {
	pub time: Option<f64>,
	pub role: JsString,
	pub data: JsString,
	pub json: JsString,
}

#[derive(Debug, Clone, Default)]
pub struct Module {
	pub lorebooks: Vec<JsString>,
	pub namespace: Option<JsString>,
	pub assets: Option<Vec<JsString>>,
}

#[derive(Debug, Clone, Default)]
pub struct Variables {
	pub locals: HashMap<JsString, JsString>,
	pub globals: HashMap<JsString, JsString>,
	pub defaults: HashMap<JsString, JsString>,
}

impl Variables {
	pub(crate) fn set_local(&mut self, key: &JsStr, value: Option<&JsStr>) {
		match value {
			Some(value) => match self.locals.get_mut(key) {
				Some(old) => {
					old.clear();
					old.push_str(value);
				}
				None => drop(self.locals.insert(key.to_owned(), value.to_owned())),
			},
			None => drop(self.locals.remove(key)),
		}
	}

	pub(crate) fn local(&self, key: &JsStr) -> &JsStr {
		self.locals.get(key).or_else(|| self.defaults.get(key)).map_or(NULL, |v| v)
	}

	pub(crate) fn global(&self, key: &JsStr) -> &JsStr {
		self.globals.get(key).map_or(NULL, |v| v)
	}
}
