use common::{
    Span, Spanned,
    pool::{DedupPoolId, PoolId},
};
use slynx_parser::{ASTStatement, TypeContext};

use crate::{HirStatement, Result, builders::HirQueueBuilder, term::Term};

use super::{ExpressionBuilder, ExpressionDescriptor};

impl ExpressionBuilder {
    pub(crate) fn build_statement(
        &mut self,
        queue: &HirQueueBuilder<'_>,
        statement: &Spanned<DedupPoolId<ASTStatement>>,
        context: &TypeContext,
    ) -> Result<Spanned<PoolId<HirStatement>>> {
        let (data, span) = self.build_statement_data(queue, statement, context)?;
        let id = queue.hir.store.insert_statement(data);
        Ok(span.make_spanned(id))
    }

    /// Builds a statement and returns the raw `HirStatement` without inserting
    /// into the pool. Used for the last statement in function bodies where we
    /// may need to wrap it in an implicit return.
    pub(crate) fn build_statement_data(
        &mut self,
        queue: &HirQueueBuilder<'_>,
        statement: &Spanned<DedupPoolId<ASTStatement>>,
        context: &TypeContext,
    ) -> Result<(HirStatement, Span)> {
        let stmt = queue.get_statement(statement.data);
        let data = match stmt {
            ASTStatement::Emit(expr) => {
                let expr = self.build_expression(
                    queue,
                    ExpressionDescriptor {
                        target: *expr,
                        expected: None,
                        context,
                    },
                )?;
                HirStatement::Emit { expr }
            }
            ASTStatement::Expression(e) => {
                let expr = self.build_expression(
                    queue,
                    ExpressionDescriptor {
                        target: *e,
                        expected: None,
                        context,
                    },
                )?;

                HirStatement::Expression { expr }
            }
            ASTStatement::Var { name, ty, rhs } | ASTStatement::MutableVar { name, ty, rhs } => {
                let var_type = if let Some(ty) = ty {
                    Some(
                        queue
                            .lowerer
                            .lower_type(queue, self.file(), *ty, context)?
                            .term,
                    )
                } else {
                    None
                };
                let expr = self.build_expression(
                    queue,
                    ExpressionDescriptor {
                        target: *rhs,
                        expected: var_type,
                        context,
                    },
                )?;
                let exprty = queue.hir.view(expr.data).ty();
                let expected_type = if let Some(expected_ty) = ty {
                    queue
                        .lowerer
                        .lower_type(queue, self.file(), *expected_ty, context)?
                        .term
                } else {
                    exprty.term
                };
                let ty = self.unify_terms(queue, exprty.term, expected_type, statement.span)?;
                let varid = self.create_variable(
                    *name,
                    matches!(stmt, ASTStatement::MutableVar { .. }),
                    ty,
                );
                queue.hir.store.variable_names.insert(varid, *name);

                HirStatement::Variable {
                    name: varid,
                    value: expr,
                }
            }
            ASTStatement::Assign { lhs, rhs } => {
                let lhs = self.build_expression(
                    queue,
                    ExpressionDescriptor {
                        target: *lhs,
                        expected: None,
                        context,
                    },
                )?;
                self.is_expression_able_to_write(queue, lhs)?;
                let rhs = self.build_expression(
                    queue,
                    ExpressionDescriptor {
                        target: *rhs,
                        expected: None,
                        context,
                    },
                )?;
                self.unify_terms(
                    queue,
                    queue.hir.view(rhs.data).ty().term,
                    queue.hir.view(lhs.data).ty().term,
                    statement.span,
                )?;
                HirStatement::Assign { lhs, value: rhs }
            }
            ASTStatement::While { condition, body } => {
                let condition = self.build_expression(
                    queue,
                    ExpressionDescriptor {
                        target: *condition,
                        expected: Some(queue.hir.types.create_type(Term::boolean_type())),
                        context,
                    },
                )?;
                let body = body
                    .iter()
                    .map(|statement| self.build_statement(queue, statement, context))
                    .collect::<Result<_>>()?;

                HirStatement::While { condition, body }
            }
            ASTStatement::Return { value } => {
                let expr = value
                    .map(|v| {
                        self.build_expression(
                            queue,
                            ExpressionDescriptor {
                                target: v,
                                expected: None,
                                context,
                            },
                        )
                    })
                    .transpose()?;
                HirStatement::Return { expr }
            }
        };
        Ok((data, statement.span))
    }
}
