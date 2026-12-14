use crate::{ParseError, Parser, Result, SymbolPointer, flags::ParserFlags};
use slynx_lexer::tokens::TokenKind;

use crate::ast::{ASTExpression, ASTStatement};
use common::{Operator, Span, Spanned, pool::DedupPoolId};

impl Parser<'_> {
    ///Parses a let Statement. Until now it's only for variable declaration, so, this only parses 'let name: t = value;' or 'let name = value;', same for mut variants
    ///Maybe, in the future, more things will be parsed.
    ///Obs: this function should initialize right after 'let' token, and the `letstan` is the span of the 'let' token
    pub fn parse_let_statement(
        &mut self,
        letspan: Span,
        type_params: &[SymbolPointer],
        flags: ParserFlags,
    ) -> Result<Spanned<DedupPoolId<ASTStatement>>> {
        let mutable = if let TokenKind::Mut = self.peek()?.kind {
            self.eat()?;
            true
        } else {
            false
        };

        let name = self.expect_identifier()?;

        let vartype = match self.peek()?.kind {
            TokenKind::Colon => {
                self.eat()?;
                Some(self.parse_type(type_params)?)
            }
            _ => None,
        };
        self.expect(&TokenKind::Eq)?; //eat '='
        // A `let` is always terminated by a ';', on top of whatever context the
        // surrounding block established.
        let rhs = self.parse_expression(type_params, flags | ParserFlags::REQUIRE_SEMICOLON)?;
        let span = letspan.merge_with(rhs.span);
        let id = self.intern_statement(if mutable {
            ASTStatement::MutableVar {
                name: name.data,
                ty: vartype,
                rhs,
            }
        } else {
            ASTStatement::Var {
                name: name.data,
                ty: vartype,
                rhs,
            }
        });
        Ok(Spanned::new(id, span))
    }

    pub fn parse_while_statement(
        &mut self,
        span: Span,
        type_params: &[SymbolPointer],
        flags: ParserFlags,
    ) -> Result<Spanned<DedupPoolId<ASTStatement>>> {
        let condition = self.parse_expression(type_params, flags)?;

        let (body, block_span) = self.parse_block(type_params, flags)?;

        let id = self.intern_statement(ASTStatement::While { condition, body });
        Ok(Spanned::new(id, span.merge_with(block_span)))
    }

    pub fn parse_return_statement(
        &mut self,
        span: Span,
        type_params: &[SymbolPointer],
        flags: ParserFlags,
    ) -> Result<Spanned<DedupPoolId<ASTStatement>>> {
        // A `return` is always terminated by a ';', on top of whatever context the
        // surrounding block established.
        let semicoloned = flags | ParserFlags::REQUIRE_SEMICOLON;
        let value = if matches!(self.peek()?.kind, TokenKind::SemiColon) {
            None
        } else {
            Some(self.parse_expression(type_params, semicoloned)?)
        };
        let end_span = value.as_ref().map(|v| v.span).unwrap_or(span);
        let id = self.intern_statement(ASTStatement::Return { value });
        Ok(Spanned::new(id, span.merge_with(end_span)))
    }

    pub fn parse_statement(
        &mut self,
        type_params: &[SymbolPointer],
        flags: ParserFlags,
    ) -> Result<Spanned<DedupPoolId<ASTStatement>>> {
        match self.peek()?.kind {
            TokenKind::Let => {
                let span = self.eat()?.span;
                self.parse_let_statement(span, type_params, flags)
            }

            TokenKind::While => {
                let span = self.eat()?.span; //Consume "While"
                self.parse_while_statement(span, type_params, flags)
            }

            TokenKind::Return => {
                let span = self.eat()?.span;
                self.parse_return_statement(span, type_params, flags)
            }
            TokenKind::Emit => {
                if flags.contains(ParserFlags::ALLOW_EMIT) {
                    let span = self.eat()?.span;
                    let expr = self.parse_expression(type_params, flags)?;
                    let stmt = self.intern_statement(ASTStatement::Emit(expr));
                    Ok(span.merge_with(expr.span).make_spanned(stmt))
                } else {
                    return Err(ParseError::invalid_emit_instruction(self.peek()?.span));
                }
            }

            _ => {
                let expr = self.parse_expression(type_params, flags)?;
                let compound_op = match self.peek()?.kind {
                    TokenKind::PlusEq => Some(Operator::Add),
                    TokenKind::SubEq => Some(Operator::Sub),
                    TokenKind::StarEq => Some(Operator::Star),
                    TokenKind::SlashEq => Some(Operator::Slash),
                    TokenKind::PercentEq => Some(Operator::Remainder),
                    TokenKind::AndEq => Some(Operator::LogicAnd),
                    TokenKind::OrEq => Some(Operator::LogicOr),
                    TokenKind::BitAndEq => Some(Operator::And),
                    TokenKind::BitOrEq => Some(Operator::Or),
                    TokenKind::XorEq => Some(Operator::Xor),
                    TokenKind::ShiftLeftEq => Some(Operator::LeftShift),
                    TokenKind::ShiftRightEq => Some(Operator::RightShift),
                    _ => None,
                };

                if let Some(op) = compound_op
                    && self.expressions.get(expr.data).is_assignable()
                {
                    self.eat()?;
                    let rhs = self.parse_expression(type_params, flags)?;
                    let span = expr.span.merge_with(rhs.span);
                    let value =
                        self.intern_expression(ASTExpression::Binary { lhs: expr, op, rhs });
                    let rhs = Spanned::new(value, span);
                    let id = self.intern_statement(ASTStatement::Assign { lhs: expr, rhs });
                    Ok(Spanned::new(id, span))
                } else if matches!(self.peek()?.kind, TokenKind::Eq)
                    && self.expressions.get(expr.data).is_assignable()
                {
                    self.eat()?;
                    let rhs = self.parse_expression(type_params, flags)?;
                    let span = expr.span.merge_with(rhs.span);
                    let id = self.intern_statement(ASTStatement::Assign { lhs: expr, rhs });
                    Ok(Spanned::new(id, span))
                } else {
                    let span = expr.span;
                    let id = self.intern_statement(ASTStatement::Expression(expr));
                    Ok(Spanned::new(id, span))
                }
            }
        }
    }
}
