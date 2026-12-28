/// Convenience result alias for [`render`](crate::render).
pub type Result<T> = std::result::Result<T, Error>;

/// Errors returned by [`render`](crate::render).
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
	/// Call-frame nesting depth exceeded [`Budget::depth`](crate::Budget::depth).
	#[error("depth budget of {limit} exceeded")]
	DepthBudget {
		/// The configured limit.
		limit: u32,
	},

	/// Cumulative output and work budget exceeded
	/// [`Budget::alloc`](crate::Budget::alloc).
	#[error("alloc budget of {limit} bytes exceeded")]
	AllocBudget {
		/// The configured limit, in WTF-8 bytes.
		limit: u32,
	},

	/// Evaluation outside nested prompt and history renders reached a case where
	/// RisuAI's `risuChatParser` throws an uncaught JavaScript exception.
	///
	/// Returned only when [`CompatFlags::render_throw`](crate::CompatFlags::render_throw)
	/// is `true` and an `element` or `getglobalvar` (with
	/// [`CompatFlags::leak_proto`](crate::CompatFlags::leak_proto)) tag yields a
	/// non-string value. Inside nested prompt or history renders, throws are caught
	/// internally and restore the outer tag as literal text.
	#[error("original render throws here")]
	Throw,
}
