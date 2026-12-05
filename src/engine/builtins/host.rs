use super::{Args, Eval};
use crate::input::Context;
use crate::jsimpl::json::{self, Item};
use crate::jsimpl::{JsStr, JsString};

pub(super) fn trigger_id(ctx: &Context, out: &mut JsString) -> Option<Eval<'static>> {
	let Some(id) = &ctx.trigger_id else {
		return Some(Eval::borrowed(JsStr::lit("null")));
	};
	out.push_str(&JsStr::from_utf8(id));
	Some(Eval::Scratch)
}

pub(super) fn model(ctx: &Context) -> Option<Eval<'_>> {
	Some(Eval::borrowed(&ctx.llms.main_model))
}

pub(super) fn axmodel(ctx: &Context) -> Option<Eval<'_>> {
	Some(Eval::borrowed(&ctx.llms.aux_model))
}

pub(super) fn jbtoggled(ctx: &Context) -> Option<Eval<'static>> {
	Some(Eval::bool(ctx.host.jailbreak_on))
}

pub(super) fn maxcontext(ctx: &Context) -> Option<Eval<'static>> {
	Some(Eval::num(f64::from(ctx.host.max_context)))
}

pub(super) fn prefillsupported(ctx: &Context) -> Option<Eval<'static>> {
	Some(Eval::bool(ctx.llms.can_prefill))
}

pub(super) fn screenwidth(ctx: &Context) -> Option<Eval<'static>> {
	Some(Eval::num(f64::from(ctx.host.screen_width)))
}

pub(super) fn screenheight(ctx: &Context) -> Option<Eval<'static>> {
	Some(Eval::num(f64::from(ctx.host.screen_height)))
}

pub(super) fn metadata<'a>(
	ctx: &'a Context,
	mut args: Args,
	out: &mut JsString,
) -> Option<Eval<'a>> {
	// no key: Risu throws
	let arg = args.next()?;
	let (host, llms) = (&ctx.host, &ctx.llms);
	let text: &JsStr = match arg.to_lowercase().as_bytes() {
		// Risu: parser never knows it is mobile
		b"mobile" => return Some(Eval::bool(false)),
		b"local" => return Some(Eval::bool(*host.platform == *"local")),
		b"node" => return Some(Eval::bool(*host.platform == *"node")),
		b"risutype" => &host.platform,
		b"version" => &host.version,
		b"majorversion" | b"majorver" | b"major" => {
			host.version.split(".").next().expect("split yields one")
		}
		b"language" | b"locale" | b"lang" => &host.host_language,
		b"browserlanguage" | b"browserlocale" | b"browserlang" => &host.browser_language,
		b"modelshortname" => &llms.short_name,
		b"modelname" => &llms.full_name,
		b"modelinternalid" => &llms.internal_id,
		b"modelformat" => &llms.format,
		b"modelprovider" => &llms.provider,
		b"modeltokenizer" => &llms.tokenizer,
		b"maxcontext" => return maxcontext(ctx),
		b"imateapot" => {
			out.push_str(&JsStr::from_utf8("🫖"));
			return Some(Eval::Scratch);
		}
		_ => {
			out.push_str("Error: ");
			out.push_str(arg);
			out.push_str(" is not a valid metadata key.");
			return Some(Eval::Scratch);
		}
	};
	Some(Eval::borrowed(text))
}

pub(super) fn emotionlist(
	ctx: &Context,
	limit: usize,
	out: &mut JsString,
) -> Option<Eval<'static>> {
	Some(make_array(limit, &ctx.char.emotions, out))
}

pub(super) fn assetlist(
	ctx: &Context,
	limit: usize,
	out: &mut JsString,
) -> Option<Eval<'static>> {
	if ctx.char.is_group {
		return Some(Eval::borrowed(JsStr::lit("")));
	}
	// no asset list: Risu throws
	Some(make_array(limit, ctx.char.assets.as_ref()?, out))
}

pub(super) fn chardisplayasset(
	ctx: &Context,
	limit: usize,
	out: &mut JsString,
) -> Option<Eval<'static>> {
	Some(make_array(limit, &ctx.char.displays, out))
}

pub(super) fn moduleenabled(ctx: &Context, mut args: Args) -> Option<Eval<'static>> {
	// no arg matches a module with no namespace
	let name = args.next();
	Some(Eval::bool(ctx.mods.iter().any(|m| m.namespace.as_deref() == name)))
}

pub(super) fn moduleassetlist(
	ctx: &Context,
	limit: usize,
	mut args: Args,
	out: &mut JsString,
) -> Option<Eval<'static>> {
	let name = args.next();
	let Some(module) = ctx.mods.iter().find(|m| m.namespace.as_deref() == name) else {
		return Some(Eval::borrowed(JsStr::lit("")));
	};
	// no asset list: Risu throws
	Some(make_array(limit, module.assets.as_ref()?, out))
}

pub(super) fn lorebook(
	ctx: &Context,
	limit: usize,
	out: &mut JsString,
) -> Option<Eval<'static>> {
	// group chat has no character lore
	let of_char = ctx.char.lorebooks.iter().filter(|_| !ctx.char.is_group);
	let of_mods = ctx.mods.iter().flat_map(|m| &m.lorebooks);
	Some(make_array(limit, of_char.chain(&ctx.chat.lorebooks).chain(of_mods), out))
}

fn make_array<'a>(
	limit: usize,
	texts: impl IntoIterator<Item = &'a JsString>,
	out: &mut JsString,
) -> Eval<'static> {
	let items: Vec<Item> = texts.into_iter().map(|text| Item::from(&**text)).collect();
	match json::push_items(out, &items, limit) {
		Some(()) => Eval::Scratch,
		None => Eval::Over,
	}
}
