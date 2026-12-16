use jiff::Timestamp;
use jiff::tz::TimeZone;
use rcbs::{BoolContext, Context, JsStr, JsString, ListContext, TextContext};
use rustc_hash::{FxHashMap, FxHashSet};

const CYCLE: f64 = 146_097.0 * 86_400_000.0; // 400 years

#[derive(Debug, Clone, Default)]
pub struct Module {
	pub name: Option<JsString>,
	pub assets: Option<Vec<JsString>>,
}

#[derive(Debug, Clone, Default)]
pub struct Host {
	pub texts: FxHashMap<TextContext, JsString>,
	pub bools: FxHashSet<BoolContext>,
	pub lists: FxHashMap<ListContext, Vec<JsString>>,
	pub chat_vars: FxHashMap<JsString, JsString>,
	pub default_vars: FxHashMap<JsString, JsString>,
	pub global_vars: FxHashMap<JsString, JsString>,
	pub curr_index: Option<usize>,
	pub msg_times: Vec<Option<f64>>,
	pub modules: Vec<Module>,
	// `None`: UTC
	pub zone: Option<TimeZone>,
	pub locale_time: JsString,
	pub locale_date: JsString,
	pub now: f64,
	pub rng_seed: u64,
}

impl Host {
	pub fn set_text(&mut self, key: TextContext, value: &str) {
		self.texts.insert(key, value.into());
	}

	pub fn set_list(&mut self, key: ListContext, items: &[&str]) {
		self.lists.insert(key, items.iter().map(|&item| item.into()).collect());
	}

	fn module(&self, name: Option<&JsStr>) -> Option<&Module> {
		self.modules.iter().find(|module| module.name.as_deref() == name)
	}
}

impl Context for Host {
	fn get_text(&mut self, key: TextContext) -> Option<&JsStr> {
		self.texts.get(&key).map(|text| &**text)
	}

	fn get_bool(&mut self, key: BoolContext) -> bool {
		self.bools.contains(&key)
	}

	fn get_list_item(&mut self, key: ListContext, at: usize) -> Option<&JsStr> {
		self.lists.get(&key)?.get(at).map(|item| &**item)
	}

	fn get_list_len(&mut self, key: ListContext) -> Option<usize> {
		self.lists.get(&key).map(Vec::len)
	}

	fn set_chat_var(&mut self, key: &JsStr, value: Option<&JsStr>) {
		match value {
			Some(value) => drop(self.chat_vars.insert(key.to_owned(), value.to_owned())),
			None => drop(self.chat_vars.remove(key)),
		}
	}

	fn get_chat_var(&mut self, key: &JsStr) -> Option<&JsStr> {
		let var = self.chat_vars.get(key).or_else(|| self.default_vars.get(key));
		var.map(|var| &**var)
	}

	fn get_global_var(&mut self, key: &JsStr) -> Option<&JsStr> {
		self.global_vars.get(key).map(|var| &**var)
	}

	fn get_curr_index(&mut self) -> Option<usize> {
		self.curr_index
	}

	fn get_last_msg(&mut self, role: &JsStr, end: usize) -> Option<usize> {
		let roles = self.lists.get(&ListContext::MessageRoles)?;
		roles.get(..end)?.iter().rposition(|at| **at == *role)
	}

	fn get_msg_time(&mut self, at: usize) -> Option<Option<f64>> {
		self.msg_times.get(at).copied()
	}

	fn is_module_enabled(&mut self, name: Option<&JsStr>) -> bool {
		self.module(name).is_some()
	}

	fn get_module_asset(&mut self, name: Option<&JsStr>, at: usize) -> Option<&JsStr> {
		self.module(name)?.assets.as_ref()?.get(at).map(|asset| &**asset)
	}

	fn get_module_asset_len(&mut self, name: Option<&JsStr>) -> Option<usize> {
		self.module(name)?.assets.as_ref().map(Vec::len)
	}

	fn to_locale_time(&mut self, _time: f64) -> &JsStr {
		&self.locale_time
	}

	fn to_locale_date(&mut self, _time: f64) -> &JsStr {
		&self.locale_date
	}

	fn utc_offset(&mut self, time: f64) -> f64 {
		let Some(zone) = &self.zone else {
			return 0.0;
		};
		let min = Timestamp::MIN.as_millisecond() as f64;
		let max = Timestamp::MAX.as_millisecond() as f64;
		// far future: rules repeat every 400 years
		let time = match time > max {
			true => time - ((time - max) / CYCLE).ceil() * CYCLE,
			false => time.max(min),
		};
		let at = Timestamp::from_millisecond(time as i64).expect("in range");
		f64::from(zone.to_offset(at).seconds()) * 1000.0
	}

	fn now(&mut self) -> f64 {
		self.now
	}

	fn random(&mut self) -> f64 {
		self.rng_seed = self.rng_seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
		let mut z = self.rng_seed;
		z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
		z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
		z ^= z >> 31;
		(z >> 11) as f64 / (1u64 << 53) as f64
	}
}
