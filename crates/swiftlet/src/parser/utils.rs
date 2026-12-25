use crate::ast::Ast;
use crate::grammar::Rule;
#[cfg(any(test, feature = "debug"))]
use std::sync::Arc;

/// Returns `(origin, before_dot, after_dot)` for visualizing parser item state.
#[cfg(any(test, feature = "debug"))]
pub fn dot_state(rule: &Arc<Rule>, dot: usize) -> (String, String, String) {
    let origin = rule.origin.as_ref().as_str().to_string();

    let total = rule.expansion.len();
    let mut before_dot = String::with_capacity(dot * 8);
    let mut after_dot = String::with_capacity(total.saturating_sub(dot) * 8);

    for (index, prod) in rule.expansion.iter().enumerate() {
        let s = prod.as_ref().as_str();
        if index < dot {
            before_dot.push(' ');
            before_dot.push_str(s);
        } else {
            after_dot.push(' ');
            after_dot.push_str(s);
        }
    }

    (origin, before_dot, after_dot)
}

/// Name of the augmented start rule. `$` keeps it apart from rules named by the user.
pub(crate) const ROOT_RULE: &str = "$root";

pub(crate) fn seq_in_rule_alias(rule: &Rule, seq: &[Ast]) -> bool {
    if seq.len() == 1
        && let Some(Ast::Tree(name, _)) = seq.first()
        && let Some(alias) = rule.rule_option.alias_rule()
        && alias.iter().any(|alias| *name == alias.as_str())
    {
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use crate::grammar::{Rule, RuleMeta};
    use crate::lexer::Symbol;
    use crate::parser::utils::dot_state;
    use crate::{non_terms, terms};
    use std::sync::Arc;
    use std::sync::LazyLock;

    static RULES: LazyLock<Arc<Rule>> = LazyLock::new(|| {
        Arc::new(Rule::new(
            non_terms!("expr".to_string()),
            vec![non_terms!("expr"), terms!("id")],
            Arc::from(RuleMeta::default()),
            0,
        ))
    });

    #[test]
    fn test_dot_state_dot_at_zero() {
        let left = dot_state(&RULES, 0);
        let right = ("expr".to_string(), "".to_string(), " expr id".to_string());
        assert_eq!(left, right);
    }

    #[test]
    fn test_dot_state_dot_at_one() {
        let left = dot_state(&RULES, 1);
        let right = ("expr".to_string(), " expr".to_string(), " id".to_string());
        assert_eq!(left, right);
    }

    #[test]
    fn test_dot_state_dot_at_last() {
        let left = dot_state(&RULES, 2);
        let right = ("expr".to_string(), " expr id".to_string(), "".to_string());
        assert_eq!(left, right);
    }
}
