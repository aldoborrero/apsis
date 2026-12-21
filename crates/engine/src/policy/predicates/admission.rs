use std::collections::BTreeSet;

use cel::Program;
use cel::common::ast::{Expr, IdedExpr, LiteralValue, operators as op};

use super::super::WHEN_BYTES;
use super::facts::{FIELDS, Scalar};
use super::{AdmissionError, CompiledPredicate, Field, Limit, Scope};
use AdmissionError::{LimitExceeded, UnsupportedPredicate};

fn precheck(source: &str) -> Result<(), AdmissionError> {
    if source.len() > WHEN_BYTES {
        return Err(LimitExceeded(Limit::WhenBytes));
    }
    if source
        .bytes()
        .filter(|b| matches!(b, b'(' | b'[' | b'{'))
        .count()
        > 12
    {
        return Err(LimitExceeded(Limit::OpeningDelimiters));
    }
    // Conservative byte admission, not a parser. No calls (including macro
    // expansion) are needed; every permitted '(' follows punctuation or starts
    // the source. 0.14.3 folds adjacent unary bangs; don't accept ambiguous
    // spelling. !( !x ) is represented faithfully and remains admissible.
    let mut previous = None::<u8>;
    for b in source
        .bytes()
        .filter(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
    {
        if !(b.is_ascii_alphanumeric() || b"_.()!&|<>=-'\"".contains(&b))
            || (b == b'(' && previous.is_some_and(|p| p.is_ascii_alphanumeric() || p == b'_'))
            || (b == b'!' && previous == Some(b'!'))
            // Reject rooted names: the vendor drops a leading dot from Idents.
            || (b == b'.' && !previous.is_some_and(|p| p.is_ascii_lowercase()))
        {
            return Err(UnsupportedPredicate);
        }
        previous = Some(b);
    }
    Ok(())
}

pub(super) fn compile(scope: Scope, source: &str) -> Result<CompiledPredicate, AdmissionError> {
    precheck(source)?;
    admit(
        scope,
        Program::compile(source).map_err(|_| UnsupportedPredicate)?,
    )
}

fn admit(scope: Scope, program: Program) -> Result<CompiledPredicate, AdmissionError> {
    let mut checker = Checker {
        scope,
        fields: BTreeSet::new(),
        nodes: 0,
        depth: 0,
    };
    if !checker.visit(program.expression(), 1)?.is_bool() {
        return Err(UnsupportedPredicate);
    }
    Ok(CompiledPredicate {
        program,
        scope,
        fields: checker.fields,
        nodes: checker.nodes,
        depth: checker.depth,
    })
}

enum Operand<'a> {
    Boolean,
    Field(Field),
    Literal(Scalar<'a>),
}

impl Operand<'_> {
    fn is_bool(&self) -> bool {
        matches!(
            self,
            Self::Boolean | Self::Field(Field::AudioOriginal) | Self::Literal(Scalar::Bool(_))
        )
    }
}

struct Checker {
    scope: Scope,
    fields: BTreeSet<Field>,
    nodes: usize,
    depth: usize,
}

impl Checker {
    fn charge(&mut self, depth: usize) -> Result<(), AdmissionError> {
        self.nodes += 1;
        self.depth = self.depth.max(depth);
        if self.nodes > 48 {
            return Err(LimitExceeded(Limit::Nodes));
        }
        if depth > 12 {
            return Err(LimitExceeded(Limit::Depth));
        }
        Ok(())
    }

    fn visit<'a>(
        &mut self,
        node: &'a IdedExpr,
        depth: usize,
    ) -> Result<Operand<'a>, AdmissionError> {
        self.charge(depth)?;
        match &node.expr {
            Expr::Literal(LiteralValue::Boolean(v)) => {
                Ok(Operand::Literal(Scalar::Bool(*v.inner())))
            }
            Expr::Literal(LiteralValue::Int(v)) => Ok(Operand::Literal(Scalar::Int(*v.inner()))),
            Expr::Literal(LiteralValue::String(v)) => {
                let s = v.inner();
                if s.len() > 48 {
                    return Err(LimitExceeded(Limit::LiteralBytes));
                }
                Ok(Operand::Literal(Scalar::Text(s)))
            }
            Expr::Select(s) if !s.test => {
                self.charge(depth + 1)?;
                let Expr::Ident(root) = &s.operand.expr else {
                    return Err(UnsupportedPredicate);
                };
                let field = FIELDS
                    .into_iter()
                    .find(|f| {
                        f.keys() == (root.as_str(), s.field.as_str())
                            && (f.scope() == Scope::File || f.scope() == self.scope)
                    })
                    .ok_or(UnsupportedPredicate)?;
                self.fields.insert(field);
                Ok(Operand::Field(field))
            }
            Expr::Call(c) if c.target.is_none() => {
                match (c.func_name.as_str(), c.args.as_slice()) {
                    (op::LOGICAL_NOT, [arg]) if self.visit(arg, depth + 1)?.is_bool() => (),
                    (op::LOGICAL_AND | op::LOGICAL_OR, [a, b]) => {
                        let lhs = self.visit(a, depth + 1)?;
                        let rhs = self.visit(b, depth + 1)?;
                        if !lhs.is_bool() || !rhs.is_bool() {
                            return Err(UnsupportedPredicate);
                        }
                    }
                    (
                        operator @ (op::EQUALS
                        | op::NOT_EQUALS
                        | op::LESS
                        | op::LESS_EQUALS
                        | op::GREATER
                        | op::GREATER_EQUALS),
                        [a, b],
                    ) => {
                        let (Operand::Field(field), Operand::Literal(value)) =
                            (self.visit(a, depth + 1)?, self.visit(b, depth + 1)?)
                        else {
                            return Err(UnsupportedPredicate);
                        };
                        if !field.accepts(value)
                            || (!matches!(operator, op::EQUALS | op::NOT_EQUALS)
                                && !matches!(value, Scalar::Int(_)))
                        {
                            return Err(UnsupportedPredicate);
                        }
                    }
                    _ => return Err(UnsupportedPredicate),
                }
                Ok(Operand::Boolean)
            }
            _ => Err(UnsupportedPredicate),
        }
    }
}

#[cfg(test)]
#[test]
fn rejects_expanded_vendor_nodes_even_without_byte_prefilter() {
    for source in [
        "has(audio.original)",
        "[1].all(x, true)",
        "[1].exists(x, false)",
        "audio.codec.matches('aac')",
        "audio['original']",
        "{}",
        "[]",
        "true ? true : false",
    ] {
        let program = Program::compile(source).unwrap();
        assert!(
            matches!(admit(Scope::Audio, program), Err(UnsupportedPredicate)),
            "{source}"
        );
    }
}

// Called only on admitted trees. Compare the actual vendor representation in
// place; never retain a parallel AST, executable string or private vendor IDs.
pub(super) fn same_tree(a: &IdedExpr, b: &IdedExpr) -> bool {
    match (&a.expr, &b.expr) {
        (Expr::Literal(x), Expr::Literal(y)) => x == y,
        (Expr::Ident(x), Expr::Ident(y)) => x == y,
        (Expr::Select(x), Expr::Select(y)) => {
            x.field == y.field && same_tree(&x.operand, &y.operand)
        }
        (Expr::Call(x), Expr::Call(y)) => {
            x.func_name == y.func_name
                && x.args.len() == y.args.len()
                && x.args.iter().zip(&y.args).all(|(l, r)| same_tree(l, r))
        }
        _ => false,
    }
}
