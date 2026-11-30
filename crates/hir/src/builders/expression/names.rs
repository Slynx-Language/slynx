use common::{Span, Spanned};
use module_loader::FileId;

use crate::{
    DeclarationId, HIRError, HirExpression, HirExpressionKind, HirFunctionDeclaration,
    HirStaticDeclaration, Owned, Result, SymbolPointer, VariableId, builders::HirQueueBuilder,
    context::HirSymbol,
};

use super::ExpressionBuilder;

pub(crate) enum HirName {
    Variable(VariableId),
    Static(DeclarationId<HirStaticDeclaration>),
    Function(DeclarationId<HirFunctionDeclaration>),
}

impl ExpressionBuilder {
    /// Resolves a name to either a local variable or a static declaration.
    /// Component method builders can extend this by resolving component fields
    /// before falling back to statics.
    pub(crate) fn resolve_name(
        &self,
        queue: &HirQueueBuilder,
        ptr: SymbolPointer,
        span: Span,
    ) -> Result<HirName> {
        match () {
            _ if let Some(var) = self.variables.scope.get_name(&ptr) => Ok(HirName::Variable(var)),
            _ if let Some(Owned { owner, term }) =
                queue.lowerer.lookup.find_static(ptr, self.file()) =>
            {
                let statik = queue.modules.get_entry(owner).statics().get(term);
                let id = queue.enqueue_static(statik, owner)?;
                Ok(HirName::Static(id))
            }
            _ if let Ok(f) = self.lookup_function(queue, span.make_spanned(ptr)) => {
                Ok(HirName::Function(f))
            }
            _ => Err(HIRError::name_unrecognized(self.file(), ptr, span)),
        }
    }

    /// Tries to find a function by the given `name`, if not found on the HIR, tries to insert a function with the given name, if not able, then it returns an error.
    pub(super) fn lookup_function(
        &self,
        queue: &HirQueueBuilder,
        name: Spanned<SymbolPointer>,
    ) -> Result<DeclarationId<HirFunctionDeclaration>> {
        let identifier = name.data;

        if let Some(func) = queue
            .hir
            .find_function_by_symbol(HirSymbol::new(self.file(), identifier))
        {
            Ok(func)
        } else if let Some(func) = queue
            .hir
            .get_file(self.file())
            .find_function_with_name(identifier)
        {
            Ok(func)
        } else {
            queue.find_function_named(name.data, self.file(), name.span)
        }
    }

    ///Builds an expression based on the given `name`. If its a static, builds a static expression. Otherwise, builds an identifier expression.
    pub(super) fn build_identifier(
        &self,
        queue: &HirQueueBuilder,
        name: SymbolPointer,
        expression_span: Span,
    ) -> Result<HirExpression> {
        if name == queue.hir.intern_name("Self")
            && let Some(self_ty) = self.self_type
            && let Some(struct_view) = queue.hir.view(self_ty).nominal().is_struct()
            && struct_view.fields().is_empty()
        {
            return Ok(HirExpression {
                ty: Owned::new(self.file(), self_ty),
                kind: HirExpressionKind::Object {
                    name: self_ty,
                    fields: Vec::new(),
                },
            });
        }

        match self.resolve_name(queue, name, expression_span)? {
            HirName::Variable(v) => {
                let ty = self
                    .variables
                    .get(&v)
                    .map(|var| var.type_id)
                    .expect("Expected variable to have a type defined on this builder");
                Ok(HirExpression {
                    ty: Owned::new(self.file(), ty),
                    kind: HirExpressionKind::Identifier(v),
                })
            }
            HirName::Static(s) => {
                let ty = queue.hir.get_static(s).ty;
                Ok(HirExpression {
                    ty,
                    kind: HirExpressionKind::Static { id: s },
                })
            }
            HirName::Function(f) => {
                let ty = Owned::new(f.owner, queue.hir.get_function(f).ty);
                Ok(HirExpression {
                    ty,
                    kind: HirExpressionKind::FunctionRef(f),
                })
            }
        }
    }
}
