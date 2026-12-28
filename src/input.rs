use crate::jsimpl::JsStr;

pub(crate) const STACK_LIMIT_TEXT: &str = "ERROR: Call stack limit reached";
pub(crate) const RISU_STACK_LIMIT: u8 = 20;
pub(crate) const RISU_SCOPE_LIMIT: usize = 511;

/// Execution limits enforced during a single [`render`](crate::render) call.
///
/// Defaults to `depth = 10_000` and `alloc = 64 MiB` (`64 << 20`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
	/// Maximum call-frame nesting depth across `#func` calls and nested renders
	/// (prompt macros and history items).
	///
	/// Exceeding this limit returns [`Error::DepthBudget`](crate::Error::DepthBudget).
	pub depth: u32,

	/// Cumulative output and work budget in WTF-8 bytes across the entire render.
	///
	/// Counts tag outputs, nested render sources, and iterative expansion work
	/// (such as arrays, `cbr`, and dice rolls); plain text in the input template is
	/// not counted. Exceeding this limit returns
	/// [`Error::AllocBudget`](crate::Error::AllocBudget).
	pub alloc: u32,
}

impl Default for Budget {
	fn default() -> Self {
		Self { depth: 10_000, alloc: 64 << 20 }
	}
}

/// Flags controlling whether [`render`](crate::render) reproduces specific RisuAI
/// `risuChatParser` quirks.
///
/// Two presets are provided:
/// - [`CompatFlags::PANPKA`] (default): all flags `false`. Clean behavior bounded
///   only by [`Budget`].
/// - [`CompatFlags::COMPAT`]: all flags `true`. Bug-for-bug `risuChatParser`
///   compatibility.
///
/// Because this struct is `#[non_exhaustive]`, customize individual flags starting
/// from a preset:
///
/// ```
/// use rcbs::{CompatFlags, Options};
///
/// let mut compat = CompatFlags::PANPKA;
/// compat.eager_when = true;
/// let opt = Options { compat, ..Default::default() };
/// # assert!(opt.compat.eager_when);
/// ```
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompatFlags {
	/// Caps `#func` and nested prompt/history-item call depth at 20, emitting
	/// `"ERROR: Call stack limit reached"`.
	///
	/// When `false`, call depth is bounded only by [`Budget::depth`].
	pub stack_limit: bool,

	/// Caps open tag/block nesting at 510 scopes; tags at depth 511 or deeper never
	/// close and unwind `{{` to `<`.
	///
	/// When `false`, no artificial scope cap is enforced.
	pub scope_limit: bool,

	/// Evaluates both `#when` arms eagerly before selecting the matching branch.
	///
	/// When `false`, `#when` is evaluated lazily and skips the untaken arm.
	pub eager_when: bool,

	/// Expands `call::` even inside pure or skipped blocks (such as `#pure` or
	/// false `#if` blocks).
	///
	/// When `false`, `call::` is left unevaluated in those blocks.
	pub eager_call: bool,

	/// Keeps `#func` definitions declared inside a nested prompt or history-item
	/// render alive for subsequent nested renders in the caller if any function was
	/// called.
	///
	/// When `false`, nested definitions are discarded on return.
	pub leak_funcs: bool,

	/// Mirrors JavaScript `Object.prototype` key leakage (`__proto__`,
	/// `constructor`, `toString`, etc.) in `tempvar`, `settempvar`, and
	/// `getglobalvar`.
	///
	/// When `false`, performs plain map lookups without prototype leakage.
	pub leak_proto: bool,

	/// Returns [`Error::Throw`](crate::Error::Throw) (restoring the outer tag in
	/// nested renders) when `element` or `getglobalvar` yields a non-string value.
	///
	/// When `false`, formats non-string values as text.
	pub render_throw: bool,

	/// Disables [`Options::visualize`] inside nested prompt and history renders.
	///
	/// When `false`, propagates [`Options::visualize`] to nested renders.
	pub drop_visualize: bool,

	/// Divides custom timestamp arguments in `{{time::...}}` and `{{date::...}}`
	/// by `1000`.
	///
	/// When `false`, uses the timestamp in milliseconds as given.
	pub div_timestamp: bool,
}

impl CompatFlags {
	/// Clean default mode: all compatibility quirk flags disabled.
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

	/// Full `risuChatParser` compatibility mode: all quirk flags enabled.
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

/// Controls how variable write tags (`setvar`, `addvar`, `setdefaultvar`) are
/// handled during [`render`](crate::render).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VarWrites {
	/// Leave variable write tags intact in the output without writing.
	#[default]
	Keep,

	/// Remove variable write tags from the output without writing.
	Strip,

	/// Remove variable write tags from the output and apply writes via
	/// [`Context::set_chat_var`].
	Apply,
}

/// Configuration options for [`render`](crate::render).
#[derive(Debug, Clone, Default)]
pub struct Options {
	/// Execution depth and allocation limits.
	pub budget: Budget,

	/// RisuAI `risuChatParser` quirk compatibility flags.
	pub compat: CompatFlags,

	/// How variable write tags (`setvar`, `addvar`, `setdefaultvar`) are handled.
	pub var_writes: VarWrites,

	/// Fixes the output of select non-deterministic tags (mirrors RisuAI's
	/// `tokenizeAccurate`).
	///
	/// When `true`, only the following tags are fixed: `random` and `pick` with
	/// arguments always select index `0`, and `idleduration`, `messagetime`,
	/// `messagedate`, and `messageidleduration` return `"00:00:00"`. Other tags
	/// (such as bare `{{random}}`, `roll`, `rollp`, `randint`, `dice`, `time`,
	/// `date`, and `unixtime`) are unaffected.
	pub deterministic: bool,

	/// Renders for UI display (affects `comment` and `file` tags).
	///
	/// See also [`CompatFlags::drop_visualize`].
	pub visualize: bool,
}

/// Host callback interface queried lazily by [`render`](crate::render).
///
/// Methods are invoked on demand whenever a template tag needs host data, so
/// implementations should keep lookups cheap.
pub trait Context {
	/// Returns the text context value for `key`, or `None` if missing.
	fn get_text(&mut self, key: TextContext) -> Option<&JsStr>;

	/// Returns the boolean context value for `key`.
	fn get_bool(&mut self, key: BoolContext) -> bool;

	/// Returns the item at `at` from list `key`, or `None` if missing or out of
	/// range.
	fn get_list_item(&mut self, key: ListContext, at: usize) -> Option<&JsStr>;

	/// Returns the length of list `key`, or `None` if the list itself is
	/// unavailable.
	///
	/// Return `Some(0)` for an existing empty list. Returning `None` generally
	/// leaves the tag intact as text (for example, `{{lorebook}}` stays unrendered
	/// if any of its three lists returns `None`).
	fn get_list_len(&mut self, key: ListContext) -> Option<usize>;

	/// Writes a chat variable.
	///
	/// When `value` is `None` (the template omitted the value argument, e.g.
	/// `{{setvar::k}}`), the host should reset the variable to unset so subsequent
	/// [`get_chat_var`](Self::get_chat_var) calls return its default value (or
	/// `None` if unset), rather than storing `""`.
	fn set_chat_var(&mut self, key: &JsStr, value: Option<&JsStr>);

	/// Returns the chat variable for `key`, or `None` if unset (the engine outputs
	/// `"null"` when missing).
	fn get_chat_var(&mut self, key: &JsStr) -> Option<&JsStr>;

	/// Returns the global variable for `key`, or `None` if unset (the engine
	/// outputs `"null"` when missing, unless [`CompatFlags::leak_proto`] applies).
	fn get_global_var(&mut self, key: &JsStr) -> Option<&JsStr>;

	/// Returns the zero-based index of the current chat message, or `None` if not
	/// rendering in the context of a specific message.
	fn get_curr_index(&mut self) -> Option<usize>;

	/// Returns the index of the last message strictly before `end` whose role
	/// equals `role`, or `None` if no matching message exists.
	fn get_last_msg(&mut self, role: &JsStr, end: usize) -> Option<usize>;

	/// Returns the Unix timestamp in milliseconds for the message at `at`.
	///
	/// - `None`: no message exists at `at`.
	/// - `Some(None)`: the message exists but has no recorded timestamp.
	/// - `Some(Some(ms))`: the message timestamp in milliseconds since the Unix
	///   epoch.
	fn get_msg_time(&mut self, at: usize) -> Option<Option<f64>>;

	/// Returns whether the module with namespace `name` is enabled.
	///
	/// `name` is `None` when the tag omits the namespace argument, matching a
	/// module without a namespace.
	fn is_module_enabled(&mut self, name: Option<&JsStr>) -> bool;

	/// Returns the asset name at `at` for module `name`, or `None` if missing or
	/// out of range.
	fn get_module_asset(&mut self, name: Option<&JsStr>, at: usize) -> Option<&JsStr>;

	/// Returns the number of assets for module `name`, or `None` if unavailable.
	fn get_module_asset_len(&mut self, name: Option<&JsStr>) -> Option<usize>;

	/// Formats a Unix timestamp `time` (milliseconds) as a locale time string
	/// (equivalent to JavaScript `Date.prototype.toLocaleTimeString`).
	fn to_locale_time(&mut self, time: f64) -> &JsStr;

	/// Formats a Unix timestamp `time` (milliseconds) as a locale date string
	/// (equivalent to JavaScript `Date.prototype.toLocaleDateString`).
	fn to_locale_date(&mut self, time: f64) -> &JsStr;

	/// Returns the local UTC offset in milliseconds at `time` (milliseconds since
	/// the Unix epoch), matching `-new Date(time).getTimezoneOffset() * 60_000`.
	fn utc_offset(&mut self, time: f64) -> f64;

	/// Returns the current Unix timestamp in milliseconds (equivalent to
	/// `Date.now()`).
	fn now(&mut self) -> f64;

	/// Returns a random floating-point number in `[0.0, 1.0)` (equivalent to
	/// `Math.random()`).
	fn random(&mut self) -> f64;
}

/// Keys for text values requested through [`Context::get_text`].
///
/// Unless noted otherwise on a variant, returning `None` leaves the tag intact as
/// text.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextContext {
	/// User display name (`{{user}}`).
	UserName,

	/// User persona prompt text, rendered recursively (`{{persona}}`,
	/// `{{userpersona}}`).
	Persona,

	/// Character name or nickname (`{{char}}`, `{{bot}}`).
	CharName,

	/// Character identifier used to seed deterministic PRNG (`{{pick}}`,
	/// `{{rollp}}`).
	CharId,

	/// Character personality text, rendered recursively (`{{personality}}`,
	/// `{{charpersona}}`).
	Personality,

	/// Character description text, rendered recursively (`{{description}}`,
	/// `{{chardesc}}`).
	Description,

	/// Character scenario text, rendered recursively (`{{scenario}}`).
	Scenario,

	/// Character example dialogue text, rendered recursively
	/// (`{{exampledialogue}}`, `{{examplemessage}}`).
	ExampleMsg,

	/// Chat identifier appended to [`Self::CharId`] when seeding deterministic
	/// PRNG (`{{pick}}`, `{{rollp}}`). Treated as `""` when missing.
	ChatId,

	/// Author's note text, rendered recursively when non-empty (`{{authornote}}`).
	/// Returns `""` when missing or empty.
	AuthorNote,

	/// Explicit role override for the current render (`{{role}}`). Takes
	/// precedence when non-empty; falls through to other role lookups when missing
	/// or empty.
	CurrentRole,

	/// Fallback role for `{{role}}` when [`Self::CurrentRole`],
	/// [`BoolContext::IsGreeting`], and [`Context::get_curr_index`] do not apply.
	/// Defaults to `"null"` when missing.
	DefaultRole,

	/// Character greeting (first message) text, used as message 0 in history and
	/// as fallback for previous-message lookups (`{{previouscharchat}}`,
	/// `{{previoususerchat}}`, `{{history}}`).
	Greeting,

	/// Selected greeting index formatted as text, e.g. `"-1"` for the default
	/// first message (`{{firstmsgindex}}`, `{{firstmessageindex}}`).
	GreetingIndex,

	/// Main system prompt text, rendered recursively (`{{mainprompt}}`,
	/// `{{systemprompt}}`).
	MainPrompt,

	/// Jailbreak prompt text, rendered recursively (`{{jb}}`, `{{jailbreak}}`).
	Jailbreak,

	/// Global/system note text, rendered recursively (`{{globalnote}}`,
	/// `{{systemnote}}`, `{{ujb}}`).
	GlobalNote,

	/// Current trigger identifier (`{{trigger_id}}`). Defaults to `"null"` when
	/// missing.
	TriggerId,

	/// Host application version string, e.g. `"1234.5.67"`
	/// (`{{metadata::version}}`, `{{metadata::majorversion}}`).
	Version,

	/// Host runtime platform, e.g. `"web"`, `"local"`, or `"node"`
	/// (`{{metadata::risutype}}`, `{{metadata::local}}`, `{{metadata::node}}`).
	/// Defaults to `"web"` for `risutype` and `false` for `local`/`node` when
	/// missing.
	Platform,

	/// Host UI language/locale (`{{metadata::language}}`, `{{metadata::locale}}`,
	/// `{{metadata::lang}}`).
	HostLanguage,

	/// Browser language/locale (`{{metadata::browserlanguage}}`,
	/// `{{metadata::browserlocale}}`, `{{metadata::browserlang}}`).
	BrowserLanguage,

	/// Viewport or screen width as text (`{{screenwidth}}`).
	ScreenWidth,

	/// Viewport or screen height as text (`{{screenheight}}`).
	ScreenHeight,

	/// Maximum context token limit as text (`{{maxcontext}}`,
	/// `{{metadata::maxcontext}}`).
	MaxContext,

	/// Active model full name (`{{metadata::modelname}}`).
	ModelFullName,

	/// Active model short name (`{{metadata::modelshortname}}`).
	ModelShortName,

	/// Active model internal identifier (`{{metadata::modelinternalid}}`).
	ModelInternalId,

	/// Main AI model identifier (`{{model}}`).
	MainModel,

	/// Auxiliary/sub AI model identifier (`{{axmodel}}`).
	AuxModel,

	/// Active model format identifier (`{{metadata::modelformat}}`).
	ModelFormat,

	/// Active model provider identifier (`{{metadata::modelprovider}}`).
	ModelProvider,

	/// Active model tokenizer identifier (`{{metadata::modeltokenizer}}`).
	ModelTokenizer,
}

/// Keys for boolean flags requested through [`Context::get_bool`].
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BoolContext {
	/// Whether the selected character is a group chat (`{{assetlist}}` returns
	/// `""` when `true`).
	IsGroup,

	/// Whether the current render is for the greeting / first message
	/// (`{{isfirstmsg}}`, `{{isfirstmessage}}`, and `"char"` fallback in
	/// `{{role}}`).
	IsGreeting,

	/// Whether jailbreak prompt injection is enabled (`{{jbtoggled}}`).
	JailbreakOn,

	/// Whether the active model supports assistant prefill (`{{prefillsupported}}`,
	/// `{{prefill}}`).
	CanPrefill,

	/// Whether the target character for the current render is a group
	/// (`{{personality}}`, `{{description}}`, `{{scenario}}`, and
	/// `{{exampledialogue}}` return `""` without rendering when `true`).
	IsCharGroup,

	/// Whether the host reports a mobile environment (`{{metadata::mobile}}`).
	///
	/// Return `false` to match upstream RisuAI behavior.
	IsMobile,
}

/// Keys for indexed string lists requested through [`Context::get_list_len`] and
/// [`Context::get_list_item`].
///
/// Return `Some(0)` from [`Context::get_list_len`] when a list exists but is empty;
/// returning `None` generally leaves the tag intact as text.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ListContext {
	/// JSON-serialized chat message objects (e.g. `{"role":"user","data":"..."}`),
	/// updated with rendered `data` by `{{history}}`, `{{userhistory}}`, and
	/// `{{charhistory}}`.
	Messages,

	/// Raw text (`data`) of each chat message in order (`{{lastmessage}}`,
	/// `{{lastmessageid}}`, `{{previouschatlog}}`, `{{previouscharchat}}`,
	/// `{{previoususerchat}}`, `{{history}}`, etc.).
	///
	/// Its length also determines the chat message count.
	MessageTexts,

	/// Role string (e.g. `"user"`, `"char"`) of each chat message in order
	/// (`{{role}}`, `{{history::role}}`, `{{userhistory}}`, `{{charhistory}}`).
	MessageRoles,

	/// Available emotion image names for the current character (`{{emotionlist}}`).
	Emotions,

	/// Character display asset names (`{{chardisplayasset}}`).
	Displays,

	/// Additional asset names for the current character (`{{assetlist}}`).
	Assets,

	/// JSON-serialized character-level lorebook entries (`{{lorebook}}`,
	/// `{{worldinfo}}`).
	CharLorebooks,

	/// JSON-serialized chat-level lorebook entries (`{{lorebook}}`,
	/// `{{worldinfo}}`).
	ChatLorebooks,

	/// JSON-serialized module-level lorebook entries (`{{lorebook}}`,
	/// `{{worldinfo}}`).
	ModuleLorebooks,
}
