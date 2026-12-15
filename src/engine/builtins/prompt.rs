use super::Eval;
use crate::input::Context;
use crate::jsimpl::{JsStr, JsString};

pub(super) fn personality(ctx: &Context) -> Option<Eval<'_>> {
	of_char(ctx, &ctx.char.personality)
}

pub(super) fn description(ctx: &Context) -> Option<Eval<'_>> {
	of_char(ctx, &ctx.char.description)
}

pub(super) fn scenario(ctx: &Context) -> Option<Eval<'_>> {
	of_char(ctx, &ctx.char.scenario)
}

pub(super) fn exampledialogue(ctx: &Context) -> Option<Eval<'_>> {
	of_char(ctx, &ctx.char.example_msg)
}

pub(super) fn persona(ctx: &Context) -> Option<Eval<'_>> {
	Some(Eval::Render(&ctx.user.persona))
}

pub(super) fn mainprompt(ctx: &Context) -> Option<Eval<'_>> {
	Some(Eval::Render(&ctx.main_prompt))
}

pub(super) fn jb(ctx: &Context) -> Option<Eval<'_>> {
	Some(Eval::Render(&ctx.jailbreak))
}

pub(super) fn globalnote(ctx: &Context) -> Option<Eval<'_>> {
	Some(Eval::Render(&ctx.global_note))
}

pub(super) fn authornote(ctx: &Context) -> Option<Eval<'_>> {
	let note = &ctx.chat.note;
	// no note: Risu skips the parse
	Some(if note.is_empty() {
		Eval::borrowed(JsStr::from_str(""))
	} else {
		Eval::Render(note)
	})
}

// group chat has no character text
fn of_char<'a>(ctx: &'a Context, text: &'a JsString) -> Option<Eval<'a>> {
	Some(if ctx.char.is_group {
		Eval::borrowed(JsStr::from_str(""))
	} else {
		Eval::Render(text)
	})
}
