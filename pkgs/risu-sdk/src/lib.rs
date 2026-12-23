#[cfg(all(target_arch = "wasm32", target_feature = "atomics"))]
compile_error!("risu-sdk-wasm requires single-threaded wasm32");

use std::borrow::Cow;

use rcbs::{
	BoolContext, Budget, CompatFlags, Context, JsStr, JsString, ListContext, Options,
	TextContext, VarWrites,
};
use rustc_hash::FxHashMap;

const FLAG_RUN_VAR: u32 = 1;
const FLAG_RM_VAR: u32 = 2;
const FLAG_DETERMINISTIC: u32 = 4;
const FLAG_VISUALIZE: u32 = 8;
const FLAG_COMPAT: u32 = 16;
const FLAG_DEPTH: u32 = 32;
const FLAG_ALLOC: u32 = 64;

const STATUS_BORROWED: u32 = 0;
const STATUS_OWN_UTF8: u32 = 1;
const STATUS_OWN_WTF8: u32 = 2;
const STATUS_ERR: u32 = 3;

const VAR_CACHE_CAP: usize = 4096;

const MSG_TIME_NONE: u32 = 0;
const MSG_TIME_EMPTY: u32 = 1;
const MSG_TIME_SOME: u32 = 2;

struct WasmCell<T>(std::cell::UnsafeCell<T>);

// SAFETY: non-atomics wasm32 is single-threaded.
unsafe impl<T> Sync for WasmCell<T> {}

mod src_buf {
	use std::cell::UnsafeCell;

	use rcbs::JsString;

	use super::WasmCell;

	static BUF: WasmCell<JsString> = WasmCell(UnsafeCell::new(JsString::new()));

	pub(super) fn alloc(cap: usize) -> *mut u8 {
		// SAFETY: single-threaded; no live borrow.
		let buf = unsafe { (&mut *BUF.0.get()).as_mut_vec() };
		buf.clear();
		buf.reserve(cap);
		buf.as_mut_ptr()
	}

	/// # Safety
	/// The host must have initialized `len` valid WTF-8 bytes via [`alloc`].
	pub(super) unsafe fn take(len: usize) -> JsString {
		// SAFETY: single-threaded; no live borrow.
		let src = unsafe { &mut *BUF.0.get() };
		let buf = unsafe { src.as_mut_vec() };
		assert!(len <= buf.capacity(), "input length exceeds buffer capacity");
		unsafe { buf.set_len(len) };
		std::mem::take(src)
	}

	pub(super) fn put(value: JsString) {
		// SAFETY: single-threaded; no live borrow.
		unsafe { *BUF.0.get() = value };
	}

	pub(super) fn ptr() -> *const u8 {
		// SAFETY: single-threaded; no live `&mut`.
		unsafe { (&*BUF.0.get()).as_bytes().as_ptr() }
	}

	pub(super) fn len() -> usize {
		// SAFETY: single-threaded; no live `&mut`.
		unsafe { (&*BUF.0.get()).as_bytes().len() }
	}
}

mod ctx_buf {
	use std::cell::UnsafeCell;

	use rcbs::JsStr;

	use super::{Host, WasmCell};

	static BUF: WasmCell<Vec<u8>> = WasmCell(UnsafeCell::new(Vec::new()));

	pub(super) fn alloc(cap: usize) -> *mut u8 {
		// SAFETY: single-threaded; no live borrow.
		let buf = unsafe { &mut *BUF.0.get() };
		buf.clear();
		buf.reserve(cap);
		buf.as_mut_ptr()
	}

	/// # Safety
	/// The host must have initialized `len` valid WTF-8 bytes via [`alloc`].
	pub(super) unsafe fn read(_: &mut Host, len: i32) -> Option<&JsStr> {
		let len = usize::try_from(len).ok()?;
		// SAFETY: single-threaded; lifetime bound to `&mut Host`.
		let buf = unsafe { &mut *BUF.0.get() };
		assert!(len <= buf.capacity(), "host wrote past buffer capacity");
		unsafe { buf.set_len(len) };
		Some(unsafe { JsStr::from_bytes_unchecked(buf.as_slice()) })
	}
}

mod ctx_env {
	#[link(wasm_import_module = "env")]
	unsafe extern "C" {
		pub(super) fn get_text(key: u32) -> i32;
		pub(super) fn get_bool(key: u32) -> u32;
		pub(super) fn get_list_item(key: u32, at: usize) -> i32;
		pub(super) fn get_list_len(key: u32) -> i32;
		pub(super) fn set_chat_var(
			kp: *const u8,
			kl: i32,
			vp: *const u8,
			vl: i32,
			wf: u32,
		);
		pub(super) fn get_chat_var(kp: *const u8, kl: i32, wf: u32) -> i32;
		pub(super) fn get_global_var(kp: *const u8, kl: i32, wf: u32) -> i32;
		pub(super) fn get_curr_index() -> i32;
		pub(super) fn get_last_msg(rp: *const u8, rl: i32, end: usize, wf: u32) -> i32;
		pub(super) fn get_msg_time(at: usize, out: *mut f64) -> u32;
		pub(super) fn is_module_enabled(np: *const u8, nl: i32, wf: u32) -> u32;
		pub(super) fn get_module_asset(np: *const u8, nl: i32, at: usize, wf: u32)
		-> i32;
		pub(super) fn get_module_asset_len(np: *const u8, nl: i32, wf: u32) -> i32;
		pub(super) fn to_locale_time(time: f64) -> i32;
		pub(super) fn to_locale_date(time: f64) -> i32;
		pub(super) fn utc_offset(time: f64) -> f64;
		pub(super) fn now() -> f64;
		pub(super) fn random() -> f64;
	}
}

#[unsafe(no_mangle)]
pub extern "C" fn render(len: usize, flags: u32, depth: u32, alloc: u32) -> u32 {
	let default = Budget::default();
	let opt = Options {
		budget: Budget {
			depth: if flags & FLAG_DEPTH != 0 { depth } else { default.depth },
			alloc: if flags & FLAG_ALLOC != 0 { alloc } else { default.alloc },
		},
		compat: if flags & FLAG_COMPAT != 0 {
			CompatFlags::COMPAT
		} else {
			CompatFlags::PANPKA
		},
		var_writes: if flags & FLAG_RM_VAR != 0 {
			VarWrites::Strip
		} else if flags & FLAG_RUN_VAR != 0 {
			VarWrites::Apply
		} else {
			VarWrites::Keep
		},
		deterministic: flags & FLAG_DETERMINISTIC != 0,
		visualize: flags & FLAG_VISUALIZE != 0,
	};
	let mut host = Host::default();
	// SAFETY: host wrote `len` WTF-8 bytes.
	let mut src = unsafe { src_buf::take(len) };
	let result = rcbs::render(&src, &opt, &mut host);
	host.flush();
	match result {
		Ok(Cow::Borrowed(_)) => {
			src_buf::put(src);
			STATUS_BORROWED
		}
		Ok(Cow::Owned(out)) => {
			let status =
				if out.is_well_formed() { STATUS_OWN_UTF8 } else { STATUS_OWN_WTF8 };
			src_buf::put(out);
			status
		}
		Err(err) => {
			let msg = err.to_string();
			// SAFETY: UTF-8 is WTF-8.
			let buf = unsafe { src.as_mut_vec() };
			buf.clear();
			buf.extend_from_slice(msg.as_bytes());
			src_buf::put(src);
			STATUS_ERR
		}
	}
}

#[unsafe(no_mangle)]
pub extern "C" fn ctx_buf(cap: usize) -> *mut u8 {
	ctx_buf::alloc(cap)
}

#[unsafe(no_mangle)]
pub extern "C" fn src_buf(cap: usize) -> *mut u8 {
	src_buf::alloc(cap)
}

#[unsafe(no_mangle)]
pub extern "C" fn out_ptr() -> *const u8 {
	src_buf::ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn out_len() -> usize {
	src_buf::len()
}

struct FFIStr {
	ptr: *const u8,
	len: i32,
	wf: u32,
}

impl FFIStr {
	fn from_str(s: &JsStr) -> Self {
		let bytes = s.as_bytes();
		let len = i32::try_from(bytes.len()).expect("string exceeds i32::MAX bytes");
		Self { ptr: bytes.as_ptr(), len, wf: u32::from(s.is_well_formed()) }
	}

	fn from_opt(s: Option<&JsStr>) -> Self {
		match s {
			Some(s) => Self::from_str(s),
			None => Self { ptr: std::ptr::null(), len: -1, wf: 1 },
		}
	}
}

struct VarCache {
	val: Option<JsString>,
	seq: u32,
}

#[derive(Default)]
struct Host {
	cache: FxHashMap<JsString, VarCache>,
	seq: u32,
}

impl Host {
	fn flush(&mut self) {
		if self.seq == 0 {
			return;
		}
		let mut dirty: Vec<_> =
			self.cache.iter_mut().filter(|(_, var)| var.seq != 0).collect();
		dirty.sort_unstable_by_key(|(_, var)| var.seq);
		for (key, var) in dirty {
			let key = FFIStr::from_str(key);
			let val = FFIStr::from_opt(var.val.as_deref());
			// SAFETY: slices live for call.
			unsafe {
				ctx_env::set_chat_var(
					key.ptr,
					key.len,
					val.ptr,
					val.len,
					key.wf | (val.wf << 1),
				)
			};
		}
		self.cache.retain(|_, var| {
			let clean = var.seq == 0;
			var.seq = 0;
			clean || var.val.is_some()
		});
		self.seq = 0;
	}

	fn flush_if_full(&mut self) {
		if self.cache.len() >= VAR_CACHE_CAP {
			self.flush();
			self.cache.clear();
		}
	}
}

impl Context for Host {
	fn get_text(&mut self, key: TextContext) -> Option<&JsStr> {
		let key = text_key(key)?;
		// SAFETY: host writes valid WTF-8.
		unsafe { ctx_buf::read(self, ctx_env::get_text(key)) }
	}

	fn get_bool(&mut self, key: BoolContext) -> bool {
		let Some(key) = bool_key(key) else {
			return false;
		};
		// SAFETY: pure host query.
		unsafe { ctx_env::get_bool(key) != 0 }
	}

	fn get_list_item(&mut self, key: ListContext, at: usize) -> Option<&JsStr> {
		let key = list_key(key)?;
		// SAFETY: host writes valid WTF-8.
		unsafe { ctx_buf::read(self, ctx_env::get_list_item(key, at)) }
	}

	fn get_list_len(&mut self, key: ListContext) -> Option<usize> {
		let key = list_key(key)?;
		// SAFETY: pure host query.
		usize::try_from(unsafe { ctx_env::get_list_len(key) }).ok()
	}

	fn set_chat_var(&mut self, key: &JsStr, value: Option<&JsStr>) {
		if self
			.cache
			.get(key)
			.is_some_and(|var| var.seq != 0 && var.val.is_some() != value.is_some())
		{
			self.flush();
		}
		let var = match self.cache.get_mut(key) {
			Some(var) => var,
			None => {
				self.flush_if_full();
				self.cache.entry(key.to_owned()).or_insert(VarCache { val: None, seq: 0 })
			}
		};
		match (value, &mut var.val) {
			(Some(value), Some(val)) => {
				val.clear();
				val.push_str(value);
			}
			(value, val) => *val = value.map(ToOwned::to_owned),
		}
		if var.seq == 0 {
			self.seq += 1;
			var.seq = self.seq;
		}
	}

	fn get_chat_var(&mut self, key: &JsStr) -> Option<&JsStr> {
		let cached = self.cache.get(key).map(|var| var.val.is_some() || var.seq == 0);
		if cached != Some(true) {
			if cached.is_some() {
				self.flush();
			} else {
				self.flush_if_full();
			}
			let ffi = FFIStr::from_str(key);
			// SAFETY: `key` lives for call; host writes valid WTF-8.
			let val = unsafe {
				ctx_buf::read(self, ctx_env::get_chat_var(ffi.ptr, ffi.len, ffi.wf))
			}
			.map(ToOwned::to_owned);
			self.cache.insert(key.to_owned(), VarCache { val, seq: 0 });
		}
		self.cache[key].val.as_deref()
	}

	fn get_global_var(&mut self, key: &JsStr) -> Option<&JsStr> {
		let key = FFIStr::from_str(key);
		// SAFETY: `key` lives for call; host writes valid WTF-8.
		unsafe { ctx_buf::read(self, ctx_env::get_global_var(key.ptr, key.len, key.wf)) }
	}

	fn get_curr_index(&mut self) -> Option<usize> {
		// SAFETY: pure host query.
		usize::try_from(unsafe { ctx_env::get_curr_index() }).ok()
	}

	fn get_last_msg(&mut self, role: &JsStr, end: usize) -> Option<usize> {
		let role = FFIStr::from_str(role);
		// SAFETY: `role` lives for call.
		usize::try_from(unsafe {
			ctx_env::get_last_msg(role.ptr, role.len, end, role.wf)
		})
		.ok()
	}

	fn get_msg_time(&mut self, at: usize) -> Option<Option<f64>> {
		let mut out = 0.0f64;
		// SAFETY: `out` lives for call.
		match unsafe { ctx_env::get_msg_time(at, &raw mut out) } {
			MSG_TIME_NONE => None,
			MSG_TIME_EMPTY => Some(None),
			MSG_TIME_SOME => Some(Some(out)),
			status => panic!("illegal get_msg_time status (got {status})"),
		}
	}

	fn is_module_enabled(&mut self, name: Option<&JsStr>) -> bool {
		let name = FFIStr::from_opt(name);
		// SAFETY: `name` lives for call.
		unsafe { ctx_env::is_module_enabled(name.ptr, name.len, name.wf) != 0 }
	}

	fn get_module_asset(&mut self, name: Option<&JsStr>, at: usize) -> Option<&JsStr> {
		let name = FFIStr::from_opt(name);
		// SAFETY: `name` lives for call; host writes valid WTF-8.
		unsafe {
			ctx_buf::read(self, ctx_env::get_module_asset(name.ptr, name.len, at, name.wf))
		}
	}

	fn get_module_asset_len(&mut self, name: Option<&JsStr>) -> Option<usize> {
		let name = FFIStr::from_opt(name);
		// SAFETY: `name` lives for call.
		usize::try_from(unsafe {
			ctx_env::get_module_asset_len(name.ptr, name.len, name.wf)
		})
		.ok()
	}

	fn to_locale_time(&mut self, time: f64) -> &JsStr {
		// SAFETY: host writes valid WTF-8.
		unsafe { ctx_buf::read(self, ctx_env::to_locale_time(time)) }
			.expect("host returned null for to_locale_time")
	}

	fn to_locale_date(&mut self, time: f64) -> &JsStr {
		// SAFETY: host writes valid WTF-8.
		unsafe { ctx_buf::read(self, ctx_env::to_locale_date(time)) }
			.expect("host returned null for to_locale_date")
	}

	fn utc_offset(&mut self, time: f64) -> f64 {
		// SAFETY: pure host query.
		unsafe { ctx_env::utc_offset(time) }
	}

	fn now(&mut self) -> f64 {
		// SAFETY: pure host query.
		unsafe { ctx_env::now() }
	}

	fn random(&mut self) -> f64 {
		// SAFETY: pure host query.
		unsafe { ctx_env::random() }
	}
}

fn text_key(key: TextContext) -> Option<u32> {
	Some(match key {
		TextContext::UserName => 0,
		TextContext::Persona => 1,
		TextContext::CharName => 2,
		TextContext::CharId => 3,
		TextContext::Personality => 4,
		TextContext::Description => 5,
		TextContext::Scenario => 6,
		TextContext::ExampleMsg => 7,
		TextContext::ChatId => 8,
		TextContext::AuthorNote => 9,
		TextContext::CurrentRole => 10,
		TextContext::DefaultRole => 11,
		TextContext::Greeting => 12,
		TextContext::GreetingIndex => 13,
		TextContext::MainPrompt => 14,
		TextContext::Jailbreak => 15,
		TextContext::GlobalNote => 16,
		TextContext::TriggerId => 17,
		TextContext::Version => 18,
		TextContext::Platform => 19,
		TextContext::HostLanguage => 20,
		TextContext::BrowserLanguage => 21,
		TextContext::ScreenWidth => 22,
		TextContext::ScreenHeight => 23,
		TextContext::MaxContext => 24,
		TextContext::ModelFullName => 25,
		TextContext::ModelShortName => 26,
		TextContext::ModelInternalId => 27,
		TextContext::MainModel => 28,
		TextContext::AuxModel => 29,
		TextContext::ModelFormat => 30,
		TextContext::ModelProvider => 31,
		TextContext::ModelTokenizer => 32,
		_ => return None,
	})
}

fn bool_key(key: BoolContext) -> Option<u32> {
	Some(match key {
		BoolContext::IsGroup => 0,
		BoolContext::IsGreeting => 1,
		BoolContext::JailbreakOn => 2,
		BoolContext::CanPrefill => 3,
		BoolContext::IsCharGroup => 4,
		BoolContext::IsMobile => 5,
		_ => return None,
	})
}

fn list_key(key: ListContext) -> Option<u32> {
	Some(match key {
		ListContext::Messages => 0,
		ListContext::MessageTexts => 1,
		ListContext::MessageRoles => 2,
		ListContext::Emotions => 3,
		ListContext::Displays => 4,
		ListContext::Assets => 5,
		ListContext::CharLorebooks => 6,
		ListContext::ChatLorebooks => 7,
		ListContext::ModuleLorebooks => 8,
		_ => return None,
	})
}
