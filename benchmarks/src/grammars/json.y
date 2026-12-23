%start Value
%%
Value -> V<&'input str>:
    'NULL' { V::Null }
  | 'TRUE' { V::Bool(true) }
  | 'FALSE' { V::Bool(false) }
  | 'STR' { V::Str(unquote($lexer.span_str($1.unwrap().span()))) }
  | 'NUM' { V::Num($lexer.span_str($1.unwrap().span()).parse().unwrap()) }
  | '[' ']' { V::Arr(vec![]) }
  | '[' Items ']' { V::Arr($2) }
  | '{' '}' { V::Obj(vec![]) }
  | '{' Pairs '}' { V::Obj($2) }
  ;
Items -> Vec<V<&'input str>>:
    Value { vec![$1] }
  | Items ',' Value { let mut v=$1; v.push($3); v }
  ;
Pairs -> Vec<(&'input str, V<&'input str>)>:
    Pair { vec![$1] }
  | Pairs ',' Pair { let mut v=$1; v.push($3); v }
  ;
Pair -> (&'input str, V<&'input str>):
    'STR' ':' Value { (unquote($lexer.span_str($1.unwrap().span())), $3) }
  ;
%%
use crate::value::Value as V;
use crate::value::unquote;
