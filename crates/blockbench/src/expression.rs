use nolana::allocator::Allocator;
use nolana::ast::{BinaryOperator, CallKind, Expression, ParenthesizedExpression, UnaryOperator};
use nolana::parser::Parser;
use serde::Deserialize;

use crate::{BlockbenchError, invalid};

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum RawNumber {
    Number(f32),
    Text(String),
}

impl RawNumber {
    pub fn compile(self, default: f32) -> Result<Scalar, BlockbenchError> {
        match self {
            Self::Number(number) => Ok(Scalar::Constant(number)),
            Self::Text(text) if text.trim().is_empty() => Ok(Scalar::Constant(default)),
            Self::Text(text) => Scalar::parse(text.trim()),
        }
    }
}

#[derive(Debug)]
pub(crate) enum Scalar {
    Constant(f32),
    Time,
    Unary(fn(f32) -> f32, Box<Scalar>),
    Binary(fn(f32, f32) -> f32, Box<[Scalar; 2]>),
    Ternary(fn(f32, f32, f32) -> f32, Box<[Scalar; 3]>),
    Select(Box<[Scalar; 3]>),
}

impl Scalar {
    fn parse(text: &str) -> Result<Self, BlockbenchError> {
        if let Ok(value) = text.parse::<f32>()
            && value.is_finite()
        {
            return Ok(Self::Constant(value));
        }

        // Blockbench also accepts the bare 'time' alias for query.anim_time.
        let text = text.to_ascii_lowercase();
        let mut source = String::with_capacity(text.len());
        let is_separator = |c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.');
        for token in text.split_inclusive(is_separator) {
            let name = token.trim_end_matches(is_separator);
            source.push_str(if name == "time" {
                "query.anim_time"
            } else {
                name
            });
            source.push_str(&token[name.len() ..]);
        }
        let arena = Allocator::default();
        let parsed = Parser::new(&arena, &source).parse();
        if parsed.errors.is_empty()
            && let [expression] = parsed.program.body.as_slice()
            && let Some(scalar) = Self::compile(expression)
        {
            return Ok(scalar);
        }
        Err(invalid(format!(
            "unsupported animation expression {text:?}"
        )))
    }

    fn compile(expression: &Expression<'_>) -> Option<Self> {
        Some(match expression {
            Expression::NumericLiteral(value) => Self::Constant(value.value),
            Expression::BooleanLiteral(value) => Self::Constant(value.value as u8 as f32),
            Expression::Parenthesized(parenthesized) => match &**parenthesized {
                ParenthesizedExpression::Single { expression, .. } => Self::compile(expression)?,
                _ => return None,
            },
            Expression::Return(value) => Self::compile(&value.argument)?,
            Expression::Unary(unary) => Self::Unary(
                match unary.operator {
                    UnaryOperator::Negate => |value| -value,
                    UnaryOperator::Not => |value| flag(value == 0.0),
                },
                Box::new(Self::compile(&unary.argument)?),
            ),
            Expression::Binary(binary) => {
                use BinaryOperator::*;
                let operator: fn(f32, f32) -> f32 = match binary.operator {
                    Addition => |a, b| a + b,
                    Subtraction => |a, b| a - b,
                    Multiplication => |a, b| a * b,
                    Division => |a, b| if b == 0.0 { 0.0 } else { a / b },
                    Equality => |a, b| flag(a == b),
                    Inequality => |a, b| flag(a != b),
                    LessThan => |a, b| flag(a < b),
                    LessEqualThan => |a, b| flag(a <= b),
                    GreaterThan => |a, b| flag(a > b),
                    GreaterEqualThan => |a, b| flag(a >= b),
                    And => |a, b| flag(a != 0.0 && b != 0.0),
                    Or => |a, b| flag(a != 0.0 || b != 0.0),
                    Coalesce => return None,
                };
                Self::Binary(
                    operator,
                    Box::new([Self::compile(&binary.left)?, Self::compile(&binary.right)?]),
                )
            }
            Expression::Ternary(ternary) => Self::Select(Box::new([
                Self::compile(&ternary.test)?,
                Self::compile(&ternary.consequent)?,
                Self::compile(&ternary.alternate)?,
            ])),
            Expression::Call(call) => {
                let args = call
                    .arguments
                    .as_deref()
                    .map(|args| args.as_slice())
                    .unwrap_or_default();
                match (call.kind, call.callee.name, args) {
                    (CallKind::Query, "anim_time", []) => Self::Time,
                    (CallKind::Math, "pi", []) => Self::Constant(std::f32::consts::PI),
                    (CallKind::Math, name, [arg]) => {
                        let function: fn(f32) -> f32 = match name {
                            "sin" => |x| x.to_radians().sin(),
                            "cos" => |x| x.to_radians().cos(),
                            "abs" => f32::abs,
                            "sqrt" => f32::sqrt,
                            "floor" => f32::floor,
                            "ceil" => f32::ceil,
                            "round" => f32::round,
                            "trunc" => f32::trunc,
                            "exp" => f32::exp,
                            "ln" => f32::ln,
                            _ => return None,
                        };
                        Self::Unary(function, Box::new(Self::compile(arg)?))
                    }
                    (CallKind::Math, name, [first, second]) => {
                        let function: fn(f32, f32) -> f32 = match name {
                            "min" => f32::min,
                            "max" => f32::max,
                            "pow" => f32::powf,
                            "mod" => |a, b| a % b,
                            "atan2" => |a, b| a.atan2(b).to_degrees(),
                            _ => return None,
                        };
                        Self::Binary(
                            function,
                            Box::new([Self::compile(first)?, Self::compile(second)?]),
                        )
                    }
                    (CallKind::Math, name, [first, second, third]) => {
                        let function: fn(f32, f32, f32) -> f32 = match name {
                            "clamp" => |x, low, high| x.max(low).min(high),
                            "lerp" => |a, b, t| a + (b - a) * t,
                            _ => return None,
                        };
                        Self::Ternary(
                            function,
                            Box::new([
                                Self::compile(first)?,
                                Self::compile(second)?,
                                Self::compile(third)?,
                            ]),
                        )
                    }
                    _ => return None,
                }
            }
            _ => return None,
        })
    }

    pub fn sample(&self, time: f32) -> f32 {
        match self {
            Self::Constant(value) => *value,
            Self::Time => time,
            Self::Unary(f, x) => f(x.sample(time)),
            Self::Binary(f, args) => f(args[0].sample(time), args[1].sample(time)),
            Self::Ternary(f, args) => f(
                args[0].sample(time),
                args[1].sample(time),
                args[2].sample(time),
            ),
            Self::Select(args) => {
                let branch = if args[0].sample(time) != 0.0 { 1 } else { 2 };
                args[branch].sample(time)
            }
        }
    }
}

fn flag(value: bool) -> f32 {
    value as u8 as f32
}
