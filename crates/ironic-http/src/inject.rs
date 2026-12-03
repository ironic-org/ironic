//! Guards and interceptors resolved from the dependency container.

use std::marker::PhantomData;

use crate::{
    Dependency, Guard, GuardFuture, Interceptor, InterceptorNext, PipelineFuture, RequestContext,
};

/// Uses a DI provider as a guard or interceptor.
///
/// Guards written as plain values (`#[guard(MyGuard)]`) are built once when the
/// controller is defined, so they cannot receive injected services. Make the
/// guard a provider instead and reference it with `Inject`:
///
/// ```rust,ignore
/// #[derive(Injectable)]
/// struct PostOwnerGuard {
///     posts: Arc<PostsRepository>,
/// }
///
/// impl Guard for PostOwnerGuard {
///     fn can_activate<'a>(&'a self, ctx: &'a mut RequestContext) -> GuardFuture<'a> {
///         Box::pin(async move {
///             let id = ctx.request().path_parameter("id").unwrap_or_default();
///             let user = ctx.extension::<AuthContext<Identity>>() /* … */;
///             let post = self.posts.find(id).await?;
///             Ok(if post.author == user.subject() { GuardDecision::Allow } else { GuardDecision::Deny })
///         })
///     }
/// }
///
/// #[delete("/:id")]
/// #[guard(Inject::<PostOwnerGuard>::new())]
/// async fn delete(&self, #[param] id: u64) -> Result<(), HttpError> { /* … */ }
/// ```
///
/// Register `PostOwnerGuard` as a provider in the controller's module (or
/// import a module that exports it). If it is missing, application startup
/// fails with `RF_MODULE_MISSING_PROVIDER`.
///
/// The provider is resolved per request through the request scope, so its
/// scope is respected: a singleton guard is built once, a request-scoped guard
/// once per request.
pub struct Inject<T>(PhantomData<fn() -> T>);

impl<T> Inject<T> {
    /// Creates the wrapper.
    #[must_use]
    pub const fn new() -> Self {
        Self(PhantomData)
    }
}

impl<T> Default for Inject<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Clone for Inject<T> {
    fn clone(&self) -> Self {
        Self::new()
    }
}

impl<T> std::fmt::Debug for Inject<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Inject<{}>", std::any::type_name::<T>())
    }
}

impl<G: Guard> Guard for Inject<G> {
    fn can_activate<'a>(&'a self, context: &'a mut RequestContext) -> GuardFuture<'a> {
        Box::pin(async move {
            let guard = context.resolve::<G>().await?;
            guard.can_activate(context).await
        })
    }

    fn dependencies(&self) -> Vec<Dependency> {
        vec![Dependency::required::<G>()]
    }
}

impl<I: Interceptor> Interceptor for Inject<I> {
    fn intercept<'a>(
        &'a self,
        context: &'a mut RequestContext,
        next: InterceptorNext<'a>,
    ) -> PipelineFuture<'a> {
        Box::pin(async move {
            let interceptor = context.resolve::<I>().await?;
            interceptor.intercept(context, next).await
        })
    }

    fn dependencies(&self) -> Vec<Dependency> {
        vec![Dependency::required::<I>()]
    }
}
