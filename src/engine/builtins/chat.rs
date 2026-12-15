use super::{Args, Eval};
use crate::input::Context;
use crate::jsimpl::{self, JsStr, JsString};

pub(super) fn previouscharchat(ctx: &Context) -> Option<Eval<'_>> {
	// no index: search from last message
	let end = ctx.chat.current_index.map_or(ctx.chat.msgs.len(), |at| at as usize);
	before(ctx, end, "char")
}

pub(super) fn previoususerchat(ctx: &Context) -> Option<Eval<'_>> {
	match ctx.chat.current_index {
		Some(at) => before(ctx, at as usize, "user"),
		None => Some(Eval::borrowed(JsStr::from_str(""))),
	}
}

pub(super) fn lastmessage(ctx: &Context) -> Option<Eval<'_>> {
	// no message: Risu throws
	Some(Eval::borrowed(&ctx.chat.msgs.last()?.data))
}

pub(super) fn lastmessageid(ctx: &Context) -> Option<Eval<'static>> {
	Some(Eval::num(ctx.chat.msgs.len() as f64 - 1.0))
}

pub(super) fn previouschatlog<'a>(
	ctx: &'a Context,
	mut args: Args,
) -> Option<Eval<'a>> {
	let at = args.next_num();
	let msg = ctx.chat.msgs.get(at as usize).filter(|_| jsimpl::is_array_index(at));
	Some(Eval::borrowed(msg.map_or(JsStr::from_str("Out of range"), |msg| &msg.data)))
}

pub(super) fn chatindex(ctx: &Context) -> Option<Eval<'static>> {
	Some(index(ctx.chat.current_index))
}

pub(super) fn firstmsgindex(ctx: &Context) -> Option<Eval<'static>> {
	Some(index(ctx.chat.greeting_index))
}

pub(super) fn role(ctx: &Context) -> Option<Eval<'_>> {
	let chat = &ctx.chat;
	let role: &JsStr = match (&chat.current_role, chat.current_index) {
		(Some(role), _) if !role.is_empty() => role,
		_ if chat.is_greeting => JsStr::from_str("char"),
		// bad index: Risu throws
		(_, Some(at)) => &chat.msgs.get(at as usize)?.role,
		_ => chat.default_role.as_deref().unwrap_or(JsStr::from_str("null")),
	};
	Some(Eval::borrowed(role))
}

pub(super) fn isfirstmsg(ctx: &Context) -> Option<Eval<'static>> {
	Some(Eval::bool(ctx.chat.is_greeting))
}

pub(super) fn messageunixtimearray(
	ctx: &Context,
	limit: usize,
	out: &mut JsString,
) -> Option<Eval<'static>> {
	// `makeArray` of `String(time ?? 0)`
	out.push_str("[");
	for (i, msg) in ctx.chat.msgs.iter().enumerate() {
		out.push_str(if i == 0 { "\"" } else { ",\"" });
		jsimpl::push_number(out, msg.time.unwrap_or(0.0));
		out.push_str("\"");
		if out.len() > limit {
			return Some(Eval::Over);
		}
	}
	out.push_str("]");
	Some(Eval::Scratch)
}

fn before<'a>(ctx: &'a Context, end: usize, role: &str) -> Option<Eval<'a>> {
	// `end` past the list: Risu throws
	let msgs = ctx.chat.msgs.get(..end)?;
	let text: &JsStr = match msgs.iter().rfind(|msg| *msg.role == *role) {
		Some(msg) => &msg.data,
		None => ctx.greeting()?,
	};
	Some(Eval::borrowed(text))
}

fn index(at: Option<u32>) -> Eval<'static> {
	Eval::num(at.map_or(-1.0, f64::from))
}
