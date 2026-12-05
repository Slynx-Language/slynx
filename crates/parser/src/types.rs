use super::Parser;
use crate::flags::ParserFlags;
use crate::{
    ASTExpression, AliasDeclaration, GenericsMetadata, ParseCollectionDescriptor, SymbolPointer,
    Type, TypedName,
};
use crate::{Result, ast::GenericIdentifier};
use common::pool::DedupPoolId;
use common::{Span, Spanned, VisibilityModifier};
use slynx_lexer::tokens::{Token, TokenKind};
use smallvec::{SmallVec, smallvec};

enum TypeMutability {
    MutableRef,
    ImmutableRef,
    ImmutableValue,
}

impl Parser<'_> {
    ///Represents the type of 'Self' on a method call
    pub fn self_type(&self) -> DedupPoolId<Type> {
        self.intern_type(Type::Plain(GenericIdentifier {
            generic: SmallVec::new(),
            identifier: self.intern("Self"),
        }))
    }

    ///Parses a typed name. A typed name is `name: type`, which is a name that contains a type
    pub fn parse_typedname(&mut self, type_params: &[SymbolPointer]) -> Result<Spanned<TypedName>> {
        let ty = match self.peek()?.kind {
            TokenKind::BitAnd => {
                self.eat()?;
                if self.peek()?.kind == TokenKind::Mut {
                    self.eat()?;
                    TypeMutability::MutableRef
                } else {
                    TypeMutability::ImmutableRef
                }
            }
            _ => TypeMutability::ImmutableValue,
        };
        let name = self.expect_identifier()?;
        if name.data == self.intern("self") {
            let selftype = self.self_type();
            let out_type = match ty {
                TypeMutability::ImmutableValue => selftype,
                TypeMutability::MutableRef => self.intern_type(Type::MutableReference(selftype)),
                TypeMutability::ImmutableRef => self.intern_type(Type::Reference(selftype)),
            };
            return Ok(name.span.make_spanned(TypedName {
                name,
                kind: name.span.make_spanned(out_type),
            }));
        }
        self.expect(&TokenKind::Colon)?;
        let ty = self.parse_type(type_params)?;
        Ok(Spanned::new(TypedName { name, kind: ty }, name.span))
    }
    ///Parses an alias declaration which follows `alias ty = AnotherType`
    pub fn parse_alias(
        &mut self,
        init: Span,
        visibility: VisibilityModifier,
    ) -> Result<AliasDeclaration> {
        let (name, generics) = self.parse_generic_name()?;
        let clauses = self.parse_clauses(&generics)?;
        self.expect(&TokenKind::Eq)?;
        let target = self.parse_type(&generics)?;

        self.expect(&TokenKind::SemiColon)?;
        Ok(AliasDeclaration {
            generics: GenericsMetadata {
                type_params: generics,
                clauses,
                interface_implementations: Vec::new(),
            },
            visibility,
            span: init.merge_with(target.span),
            name,
            target,
        })
    }

    ///Parsing a generic name means that it will parse a name which contains after it generics, such as func F<T,K,Q>(){}, this function will then be called to parse F<T,K,Q> which is the name of the
    ///function, and returns the name of the function, and a vector containing the names of the generics
    pub fn parse_generic_name(&mut self) -> Result<(SymbolPointer, Vec<SymbolPointer>)> {
        let name = self.expect_identifier()?;
        if self.peek()?.kind != TokenKind::Lt {
            return Ok((name.data, Vec::new()));
        }
        self.expect(&TokenKind::Lt)?;
        let generics = self.parse_separated(TokenKind::Gt, TokenKind::Comma, true, |parser| {
            Ok(parser.expect_identifier()?.data)
        })?;
        self.expect(&TokenKind::Gt)?;

        Ok((name.data, generics))
    }

    ///Splits the parsed name of a generic declaration into its plain name and
    ///the list of declared type parameters. For example, `identity<T, U>`
    ///becomes `(identity, [Plain("T"), Plain("U")])`. Non-generic names return
    ///the name unchanged and an empty parameter list.
    pub fn split_type_params(
        &self,
        name: Spanned<DedupPoolId<Type>>,
    ) -> (Spanned<DedupPoolId<Type>>, Vec<SymbolPointer>) {
        let Type::Plain(gi) = &self.types[name.data] else {
            return (name, Vec::new());
        };
        if gi.generic.is_empty() {
            return (name, Vec::new());
        }
        let params = gi
            .generic
            .iter()
            .filter_map(|generic| {
                if let Type::Plain(generic_name) = &self.types[generic.data] {
                    Some(generic_name.identifier)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        let plain = self.intern_type(Type::Plain(GenericIdentifier {
            generic: SmallVec::new(),
            identifier: gi.identifier,
        }));
        (name.span.make_spanned(plain), params)
    }

    ///Looking from where this function initializes, check is this is a generic one.
    ///Note that this will only work when the function initializes on something like: N<...
    ///the '...' is what this function will check. It won't eat anything, just look ahead.
    ///`ahead` is just a parameter to know how many tokens to look ahead. When using this, it should be initialized
    ///by the index where the token after '<' is at. This function will return weather it was a generic or not, and return the amount needed to look ahead to keep going
    pub fn is_generic(&self, mut ahead: usize) -> Result<(bool, usize)> {
        let initial_ahead = ahead;
        let Token {
            kind: TokenKind::Identifier(_),
            ..
        } = self.peek_at(ahead)?
        else {
            return Ok((false, ahead));
        };

        if let TokenKind::Lt = self.peek_at(ahead + 1)?.kind {
            match self.is_generic(ahead + 2)? {
                (true, n) => ahead += n,
                (false, n) => return Ok((false, n - initial_ahead)),
            }
        }
        Ok((
            matches!(self.peek_at(ahead + 1)?.kind, TokenKind::Gt),
            ahead - initial_ahead,
        ))
    }

    ///Parses a type.
    pub fn parse_type(
        &mut self,
        type_params: &[SymbolPointer],
    ) -> Result<Spanned<DedupPoolId<Type>>> {
        let token = self.peek()?;
        let start_span = token.span;

        let ty = match &token.kind {
            TokenKind::BitAnd => {
                let span = self.expect(&TokenKind::BitAnd)?.span;
                match self.peek()?.kind {
                    TokenKind::Mut => {
                        self.expect(&TokenKind::Mut)?;
                        let ty = self.parse_type(type_params)?;
                        let id = self.intern_type(Type::MutableReference(ty.data));
                        span.merge_with(ty.span).make_spanned(id)
                    }
                    _ => {
                        let ty = self.parse_type(type_params)?;
                        let id = self.intern_type(Type::Reference(ty.data));
                        span.merge_with(ty.span).make_spanned(id)
                    }
                }
            }
            TokenKind::LParen if self.peek_at(1)?.kind == TokenKind::RParen => {
                self.expect(&TokenKind::LParen)?;
                let end_span = self.expect(&TokenKind::RParen)?.span;
                let id = self.intern_type(Type::Plain(GenericIdentifier {
                    identifier: self.intern("()"),
                    generic: smallvec![],
                }));
                start_span.merge_with(end_span).make_spanned(id)
            }
            TokenKind::LParen => {
                self.eat()?;
                let types: SmallVec<[Spanned<DedupPoolId<Type>>; 2]> = self
                    .parse_separated(TokenKind::RParen, TokenKind::Comma, false, |parser| {
                        parser.parse_type(type_params)
                    })?
                    .into();
                let span = start_span.merge_with(self.eat()?.span);
                let ty = if types.len() == 1 {
                    (types[0] as Spanned<DedupPoolId<Type>>).data
                } else {
                    self.intern_type(Type::Plain(GenericIdentifier {
                        identifier: self.intern("()"),
                        generic: types,
                    }))
                };

                span.make_spanned(ty)
            }
            TokenKind::LBracket => {
                enum TypeVariant {
                    Vector,
                    Array(DedupPoolId<ASTExpression>),
                }
                let start_span = self.eat()?.span;
                let ty = if self.peek()?.kind == TokenKind::RBracket {
                    self.eat()?;
                    TypeVariant::Vector
                } else {
                    let expr = self.parse_expression(type_params, ParserFlags::empty())?;
                    self.expect(&TokenKind::RBracket)?;
                    TypeVariant::Array(expr.data)
                };
                let inner_type = self.parse_type(type_params)?;
                let span = start_span.merge_with(inner_type.span);
                let out = match ty {
                    TypeVariant::Vector => self.intern_type(Type::Vector(inner_type.data)),
                    TypeVariant::Array(size) => {
                        self.intern_type(Type::Array(inner_type.data, size))
                    }
                };
                span.make_spanned(out)
            }
            TokenKind::Func => {
                let start = self.eat()?.span;
                self.expect(&TokenKind::LParen)?;
                let types: Vec<DedupPoolId<Type>> =
                    self.parse_collection(ParseCollectionDescriptor {
                        stop_tokens: &[TokenKind::RParen],
                        separator_token: Some(TokenKind::Comma),
                        parse_item: |p| p.parse_type(type_params).map(|t| t.data),
                    })?;
                self.eat()?; //eat rparen
                self.expect(&TokenKind::Arrow)?;
                let return_type = self.parse_type(type_params)?;
                let span = start.merge_with(return_type.span);
                span.make_spanned(self.intern_type(Type::Func {
                    arguments: types,
                    ret: return_type.data,
                }))
            }

            _ => {
                let ident = self.expect_identifier()?;
                let span = ident.span;
                if let Token {
                    kind: TokenKind::Lt,
                    ..
                } = self.peek()?
                {
                    let mut generics = SmallVec::new();
                    self.eat()?;
                    let span = loop {
                        if let TokenKind::Gt = self.peek()?.kind {
                            let end = self.eat()?.span;
                            break ident.span.merge_with(end);
                        }
                        let ty = self.parse_type(type_params)?;
                        generics.push(ty);
                        if self.peek()?.kind == TokenKind::Comma {
                            self.eat()?;
                        }
                    };
                    let id = self.intern_type(Type::Plain(GenericIdentifier {
                        generic: generics,
                        identifier: ident.data,
                    }));
                    span.make_spanned(id)
                } else {
                    let id = self.intern_type(Type::Plain(GenericIdentifier {
                        generic: smallvec![],
                        identifier: ident.data,
                    }));
                    span.make_spanned(id)
                }
            }
        };

        Ok(ty)
    }

    ///Looks ahead without consuming to check whether the current identifier is a
    ///generic application (`Name<...>`), that is, a closing `>` followed by `(`
    ///for a function call or `{` for a component expression. Must be called when
    ///the token right after the identifier is `<`. Unlike [`is_generic`](Self::is_generic),
    ///this also recognizes type arguments that do not start with an identifier,
    ///such as `funcall<[4]int>`.
    pub fn is_generic_application(&self) -> Result<bool> {
        if !matches!(self.peek_at(1)?.kind, TokenKind::Lt) {
            return Ok(false);
        }
        let mut depth = 0usize;
        let mut i = 2usize;
        loop {
            let Some(token) = self.stream.stream.get(i) else {
                return Ok(false);
            };
            match &token.kind {
                TokenKind::Lt => depth += 1,
                TokenKind::Gt => {
                    if depth == 0 {
                        return Ok(matches!(
                            self.stream.stream.get(i + 1).map(|t| &t.kind),
                            Some(TokenKind::LParen) | Some(TokenKind::LBrace)
                        ));
                    }
                    depth -= 1;
                }
                TokenKind::Question
                | TokenKind::Identifier(_)
                | TokenKind::Int(_)
                | TokenKind::Float(_)
                | TokenKind::LBracket
                | TokenKind::RBracket
                | TokenKind::LParen
                | TokenKind::RParen
                | TokenKind::Comma
                | TokenKind::Dot => {}
                _ => return Ok(false),
            }
            i += 1;
        }
    }
}
