use rustc_hash::FxHashMap;

use super::{Args, Eval};
use crate::input::{Context, Options};
use crate::jsimpl::{self, JsStr, JsString};

pub(in crate::engine) type Vars = FxHashMap<JsString, JsString>;

const RETURN: &JsStr = JsStr::lit("__return__");
const FORCE_RETURN: &JsStr = JsStr::lit("__force_return__");

pub(super) fn user(ctx: &Context) -> Option<Eval<'_>> {
	Some(Eval::borrowed(&ctx.user.name))
}

pub(super) fn char(ctx: &Context) -> Option<Eval<'_>> {
	let char = &ctx.char;
	Some(Eval::borrowed(if char.nickname.is_empty() {
		&char.name
	} else {
		&char.nickname
	}))
}

pub(super) fn ret(mut args: Args, out: &mut JsString) -> Option<Eval<'static>> {
	out.push_str(args.next().unwrap_or(JsStr::lit("null")));
	Some(Eval::Return)
}

pub(super) fn getglobalvar<'a>(ctx: &'a Context, mut args: Args) -> Option<Eval<'a>> {
	Some(Eval::borrowed(ctx.vars.global(args.next_str())))
}

pub(super) fn setdefaultvar(
	opt: &Options,
	ctx: &mut Context,
	mut args: Args,
) -> Option<Eval<'static>> {
	if runs_var(opt)? {
		let key = args.next_str();
		if matches!(ctx.vars.local(key).as_bytes(), b"" | b"null") {
			ctx.vars.set_local(key, args.next());
		}
	}
	Some(Eval::borrowed(JsStr::lit("")))
}

pub(super) fn gettempvar<'a>(vars: &'a Vars, mut args: Args) -> Option<Eval<'a>> {
	let value = vars.get(args.next_str());
	Some(Eval::borrowed(value.map_or(JsStr::lit(""), |v| v)))
}

pub(super) fn settempvar(
	vars: &mut Vars,
	mut args: Args,
	out: &mut JsString,
) -> Option<Eval<'static>> {
	let name = args.next_str();
	match args.next() {
		Some(value) => match vars.get_mut(name) {
			Some(old) => {
				old.clear();
				old.push_str(value);
			}
			None => drop(vars.insert(name.to_owned(), value.to_owned())),
		},
		// `undefined` reads as missing
		None => drop(vars.remove(name)),
	}
	if name == FORCE_RETURN && vars.get(name).is_some_and(|v| !v.is_empty()) {
		let value = vars.get(RETURN).map_or(JsStr::lit("null"), |v| v);
		out.push_str(value);
		return Some(Eval::Return);
	}
	Some(Eval::borrowed(JsStr::lit("")))
}

pub(super) fn getvar<'a>(ctx: &'a Context, mut args: Args) -> Option<Eval<'a>> {
	Some(Eval::borrowed(ctx.vars.local(args.next_str())))
}

pub(super) fn setvar(
	opt: &Options,
	ctx: &mut Context,
	mut args: Args,
) -> Option<Eval<'static>> {
	if runs_var(opt)? {
		let key = args.next_str();
		ctx.vars.set_local(key, args.next());
	}
	Some(Eval::borrowed(JsStr::lit("")))
}

pub(super) fn addvar(
	opt: &Options,
	ctx: &mut Context,
	mut args: Args,
	out: &mut JsString,
) -> Option<Eval<'static>> {
	if runs_var(opt)? {
		let key = args.next_str();
		let old = jsimpl::to_number(ctx.vars.local(key));
		jsimpl::push_number(out, old + args.next_num());
		ctx.vars.set_local(key, Some(&*out));
	}
	Some(Eval::borrowed(JsStr::lit("")))
}

fn runs_var(opt: &Options) -> Option<bool> {
	match (opt.rm_var, opt.run_var) {
		(true, _) => Some(false),    // strip tag, skip write
		(false, true) => Some(true), // strip tag, write
		(false, false) => None,      // keep raw tag
	}
}
