use super::Eval;
use crate::input::{Context, TextContext};
use crate::jsimpl::JsStr;

pub(super) fn personality(ctx: &mut dyn Context) -> Option<Eval<'_>> {
	// no value: Risu throws
	Some(Eval::Render(ctx.get_text(TextContext::Personality)?))
}

pub(super) fn description(ctx: &mut dyn Context) -> Option<Eval<'_>> {
	// no value: Risu throws
	Some(Eval::Render(ctx.get_text(TextContext::Description)?))
}

pub(super) fn scenario(ctx: &mut dyn Context) -> Option<Eval<'_>> {
	// no value: Risu throws
	Some(Eval::Render(ctx.get_text(TextContext::Scenario)?))
}

pub(super) fn exampledialogue(ctx: &mut dyn Context) -> Option<Eval<'_>> {
	// no value: Risu throws
	Some(Eval::Render(ctx.get_text(TextContext::ExampleMsg)?))
}

pub(super) fn persona(ctx: &mut dyn Context) -> Option<Eval<'_>> {
	// no value: Risu throws
	Some(Eval::Render(ctx.get_text(TextContext::Persona)?))
}

pub(super) fn mainprompt(ctx: &mut dyn Context) -> Option<Eval<'_>> {
	// no value: Risu throws
	Some(Eval::Render(ctx.get_text(TextContext::MainPrompt)?))
}

pub(super) fn jb(ctx: &mut dyn Context) -> Option<Eval<'_>> {
	// no value: Risu throws
	Some(Eval::Render(ctx.get_text(TextContext::Jailbreak)?))
}

pub(super) fn globalnote(ctx: &mut dyn Context) -> Option<Eval<'_>> {
	// no value: Risu throws
	Some(Eval::Render(ctx.get_text(TextContext::GlobalNote)?))
}

pub(super) fn authornote(ctx: &mut dyn Context) -> Option<Eval<'_>> {
	// no note: Risu skips the parse
	Some(match ctx.get_text(TextContext::AuthorNote) {
		Some(note) if !note.is_empty() => Eval::Render(note),
		_ => Eval::borrowed(JsStr::from_str("")),
	})
}
