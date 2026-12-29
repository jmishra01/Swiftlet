---
title: You asked the LLM for JSON. json.loads disagreed.
description: LLM replies arrive in code fences, with trailing commas or cut off halfway. How to read them in Python with a short grammar.
date: 2026-12-29
---
Say you are building a tool that sorts support tickets. You send each ticket to a language model and end the prompt with
a clear instruction:

```
Reply in JSON with the keys "category", "priority" and "tags".
```

You pass the reply to `json.loads`, try a few tickets, and it works. Then one day the reply looks like this:

````
Sure! Here is the ticket:

```json
{
  "category": "login",
  "priority": "high",
  "tags": ["password", "account",],
}
```

Let me know if you need anything else.
````

```output
json.decoder.JSONDecodeError: Expecting value: line 1 column 1 (char 0)
```

The answer is in there, and your program can't get it. The next reply may be fenced with `'''` and labelled `jspn`, use
Python’s `True` instead of `true`, or explain a value in a `// comment`. The prompt asked for JSON, but a prompt is a
request. Nothing forces the model to follow it.

## Check this first

Many model APIs can constrain a reply to a JSON schema, often called structured outputs. If yours can, turn it on. It
fixes the problem where it starts.

You still have to read the reply yourself when the model or the server you use has no such option, when you work with
replies you have already stored, or when a reply is cut off at the token limit. The rest of this post is for those cases.

## The quick fixes, and where they stop

The first fix is to cut out what is between the fences with a regex. That removes the chat around the JSON, but the
JSON itself still has a trailing comma after `"account"`, so it still fails.

The second fix is another regex, to delete commas before a closing bracket:

```python
import re

text = '{"summary": "the list shows [1, 2,]",}'
print(re.sub(r",\s*([\]}])", r"\1", text))
```

```output
{"summary": "the list shows [1, 2]"}
```

The trailing comma is gone, and so is a comma **inside the summary**. Your program now holds text the model never wrote,
and nothing reported it. The regex can't tell whether a comma is inside a string. To know that, something has to read the
text from the beginning and keep track of where it is. That is what a parser does.

## Describe the JSON you actually get

[Swiftlet](https://pypi.org/project/swiftlet/) is a parsing library written in Rust with Python bindings. You give it a
grammar, which describes what the text may look like, and it does the reading:

```
pip install swiftlet
```

Start with ordinary JSON, then allow each habit you have seen the model fall into:

```python
GRAMMAR = r'''
    start: value
    ?value: object | array | string | NUMBER -> number
          | TRUE -> true | FALSE -> false | NULL -> null
    object: "{" (pair ("," pair)* ","?)? "}"
    array: "[" (value ("," value)* ","?)? "]"
    pair: key ":" value
    key: string | NAME
    string: DOUBLE | SINGLE

    DOUBLE: /"(?:[^"\\]|\\.)*"/
    SINGLE: /'(?:[^'\\]|\\.)*'/
    NUMBER: /-?\d+(\.\d+)?([eE][+-]?\d+)?/
    TRUE: "true" | "True"
    FALSE: "false" | "False"
    NULL: "null" | "None"
    NAME: /[A-Za-z_]\w*/
    COMMENT: /\/\/[^\n]*|#[^\n]*|\/\*(.|\n)*?\*\//

    %import (WS)
    %ignore WS
    %ignore COMMENT
'''
```

Each forgiving part is one short line:

- `","?` allows a trailing comma.
- `SINGLE` allows single-quoted strings.
- `TRUE`, `FALSE` and `NULL` accept the Python spellings too.
- `NAME` allows a key without quotes.
- `%ignore COMMENT` skips comments.

And because a string is read as one piece, a `,]` or a `//` inside it stays where it is. You can see that here:

```example lalr
start: value
?value: object | array | string | NUMBER -> number
      | TRUE -> true | FALSE -> false | NULL -> null
object: "{" (pair ("," pair)* ","?)? "}"
array: "[" (value ("," value)* ","?)? "]"
pair: key ":" value
key: string | NAME
string: DOUBLE | SINGLE

DOUBLE: /"(?:[^"\\]|\\.)*"/
SINGLE: /'(?:[^'\\]|\\.)*'/
NUMBER: /-?\d+(\.\d+)?([eE][+-]?\d+)?/
TRUE: "true" | "True"
FALSE: "false" | "False"
NULL: "null" | "None"
NAME: /[A-Za-z_]\w*/
COMMENT: /\/\/[^\n]*|#[^\n]*|\/\*(.|\n)*?\*\//

%import (WS)
%ignore WS
%ignore COMMENT
---
{category: 'bug', "note": "see http://example.com [1,]", "open": True,}
```

## Turn the tree into a dictionary

A tree is not what your program wants. A `Transformer` has one method per rule and builds Python values while parsing:

```python
import json
import re

from swiftlet import Swiftlet, Transformer

class ToPython(Transformer):
    def start(self, child):
        return child[0]

    def string(self, child):
        quote, body = child[0][0], child[0][1:-1]
        if quote == "'":
            # Make the body safe to put between double quotes.
            body = re.sub(r'\\.|"', lambda m: {"\\'": "'", '"': '\\"'}.get(m[0], m[0]), body)
        return json.loads(f'"{body}"', strict=False)

    def number(self, child):
        return json.loads(child[0])

    def true(self, child):
        return True

    def false(self, child):
        return False

    def null(self, child):
        return None

    def key(self, child):
        return child[0]

    def pair(self, child):
        return child[0], child[1]

    def object(self, child):
        return dict(child)

    def array(self, child):
        return list(child)

parser = Swiftlet(GRAMMAR, algorithm="lalr", keep_all_tokens=False)
```

`json.loads` still does the decoding of each string and number, so escapes such as `\n` and `\u00e9` work as usual.
`strict=False` also accepts a real line break inside a string.

## Get rid of the chat

The grammar describes JSON, not “Sure! Here is the ticket”. So cut the JSON out first. This is a job a regex can do,
because a fence sits on its own line:

```python
FENCE = re.compile(r"(?:```|''')[ \t]*\w*[ \t]*\n(.*?)(?:\n[ \t]*(?:```|''')|\Z)", re.S)

def extract(reply):
    """Cut the JSON out of the chat around it."""
    fenced = FENCE.search(reply)
    if fenced:
        return fenced[1]
    start, end = reply.find("{"), reply.rfind("}")
    return reply[start:end + 1] if 0 <= start < end else reply

def parse_reply(reply):
    return parser.parse(extract(reply), transformer=ToPython())
```

It accepts ```` ``` ```` and `'''`, with any label or none, so `jspn` is no trouble. Without a fence, it takes everything
from the first `{` to the last `}`. A reply with other braces in its chat will then fail to parse, which is better than
guessing.

Now the reply that started all this:

````python
reply = '''Sure! Here is the ticket:

```json
{
  "category": "login",
  "priority": "high",
  "tags": ["password", "account",],
}
```

Let me know if you need anything else.'''

print(parse_reply(reply))
````

```output
{'category': 'login', 'priority': 'high', 'tags': ['password', 'account']}
```

And the other one:

```python
reply = """'''jspn
{'category': 'billing', 'refund': True, 'order_id': None}
'''"""

print(parse_reply(reply))
```

```output
{'category': 'billing', 'refund': True, 'order_id': None}
```

## When the reply can't be saved

Some replies should fail. This one ran out of tokens:

````python
reply = '''```json
{
  "category": "login",
  "summary": "The user cannot'''

try:
    parse_reply(reply)
except ValueError as error:
    # The first line lists what was expected; the rest shows where parsing stopped.
    print("\n".join(str(error).splitlines()[1:]))
````

```output
  "summary": "The user cannot
             ^
```

You could close the quote and the brace yourself, but then you would store half a sentence as if it were the whole one.
It is safer to ask again, and the error tells the model what went wrong. The grammar doesn't know which keys you need, so
check those too:

```python
REQUIRED = {"category", "priority", "tags"}

def ask_for_json(prompt, call_llm, tries=3):
    """call_llm takes a prompt and returns the reply as text."""
    message = prompt
    for _ in range(tries):
        try:
            data = parse_reply(call_llm(message))
        except ValueError as error:
            where = "\n".join(str(error).splitlines()[1:])
            problem = f"It could not be read here:\n{where}"
        else:
            if isinstance(data, dict) and REQUIRED <= data.keys():
                return data
            problem = f"It needs these keys: {', '.join(sorted(REQUIRED))}."
        message = f"{prompt}\n\nYour last reply was not usable. {problem}\nReply with the complete JSON only."
    raise ValueError(f"no usable JSON after {tries} tries")
```

The same ticket that broke your program now comes back as a dictionary, chat, fences, commas and all. And when a reply
is really broken, you hear about it instead of saving a guess.

## What’s next

To learn more about Swiftlet:

- [Playground](/playground/): try the grammar in your browser. Paste only the JSON, since the chat around it is removed by the Python code, not the grammar.
- [Grammar reference](/grammar/): every rule, terminal and operator the grammar supports.
- [Python package](https://pypi.org/project/swiftlet/): installation, usage and `Transformer` examples.
- [Source on GitHub](https://github.com/jmishra01/Swiftlet): the code and more examples.
