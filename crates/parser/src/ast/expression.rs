use crate::{
    ASTStatement, SymbolPointer,
    ast::{ComponentExpression, Type},
};
use common::{Operator, Spanned, pool::DedupPoolId};
use ordered_float::OrderedFloat;
use smallvec::SmallVec;

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq)]
///Simply a name that comes before an expression. It represents anything like 'name: expr', '.name:expr' etc
pub struct NamedExpr {
    pub name: SymbolPointer,
    pub expr: Spanned<DedupPoolId<ASTExpression>>,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub enum RangeType {
    ///Range type that represents everything. Same as rust's '..'
    All,
    ///Range type that represents where it starts from. Same as rust's 'x..'
    From(Spanned<DedupPoolId<ASTExpression>>),
    ///Range type that represents where it ends at. Same as rust's '..x'
    To(Spanned<DedupPoolId<ASTExpression>>),
    ///Normal range representing where it starts and where it ends at. Same as rust's 'x..y'
    Normal {
        from: Spanned<DedupPoolId<ASTExpression>>,
        to: Spanned<DedupPoolId<ASTExpression>>,
    },
    ///A basic index without ranges at all
    NoRange(Spanned<DedupPoolId<ASTExpression>>),
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub enum ASTExpression {
    IntLiteral(i64),
    StringLiteral(SymbolPointer),
    FloatLiteral(OrderedFloat<f32>),
    Identifier(SymbolPointer),
    True,
    False,
    Tuple(SmallVec<[Spanned<DedupPoolId<ASTExpression>>; 2]>),
    TupleAccess {
        tuple: Spanned<DedupPoolId<ASTExpression>>,
        index: u8,
    },
    Component(ComponentExpression),
    Binary {
        lhs: Spanned<DedupPoolId<ASTExpression>>,
        op: Operator,
        rhs: Spanned<DedupPoolId<ASTExpression>>,
    },
    ObjectExpression {
        name: Spanned<DedupPoolId<Type>>,
        fields: SmallVec<[Spanned<NamedExpr>; 4]>,
    },
    FieldAccess {
        parent: Spanned<DedupPoolId<ASTExpression>>,
        field: Spanned<DedupPoolId<ASTExpression>>,
    },
    /// A pattern-matching expression, e.g. `a matches Some(4)`.
    ///
    /// The left-hand side is any expression, and the right-hand side is a
    /// pattern: a variant reference (bare identifier), an associated variant
    /// reference (`Some(4)`), or a struct variant reference (`Foo { x: 1 }`).
    Matches {
        lhs: Spanned<DedupPoolId<ASTExpression>>,
        pattern: Spanned<DedupPoolId<ASTExpression>>,
    },
    FunctionCall {
        name: Spanned<DedupPoolId<Type>>,
        args: SmallVec<[Spanned<DedupPoolId<ASTExpression>>; 7]>,
    },
    If {
        condition: Spanned<DedupPoolId<ASTExpression>>,
        body: Vec<Spanned<DedupPoolId<ASTStatement>>>,
        else_body: Vec<Spanned<DedupPoolId<ASTStatement>>>,
    },
    Array(SmallVec<[Spanned<DedupPoolId<ASTExpression>>; 2]>),
    Vector(SmallVec<[Spanned<DedupPoolId<ASTExpression>>; 2]>),
    IndexExpression(Spanned<DedupPoolId<ASTExpression>>, RangeType),
    Reference {
        mutable: bool,
        expr: Spanned<DedupPoolId<ASTExpression>>,
    },
    Deref(Spanned<DedupPoolId<ASTExpression>>),
    Negate(Spanned<DedupPoolId<ASTExpression>>),
}

impl ASTExpression {
    pub fn is_assignable(&self) -> bool {
        matches!(
            self,
            ASTExpression::Identifier(_)
                | ASTExpression::FieldAccess { .. }
                | ASTExpression::Deref { .. }
        )
    }
}
