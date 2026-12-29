# You Said “Reply in JSON.” The Model Had Other Ideas.

*What to do when an LLM wraps its JSON in chat, fences and trailing commas*

You know this moment. Your prompt says, as plainly as you can say it:

```
Reply in JSON with the keys "category", "priority" and "tags".
```

You test it on a few support tickets. Clean JSON every time. You ship it.

Then your logs show this:

```
json.decoder.JSONDecodeError: Expecting value: line 1 column 1 (char 0)
```

You open the raw reply, and there is your answer, gift-wrapped:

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

A greeting, a code fence, two trailing commas and a friendly goodbye. A person reads it without effort. `json.loads` stops at the first letter.

And it is not always the same shape. You may get `'''jspn` instead of ```` ```json ````, `True` instead of `true`, a `// best guess` comment next to a value, or a reply that stops in the middle of a sentence.

## Before writing any code

If your model API can constrain replies to a JSON schema (often called structured outputs), use it. A format written in the prompt is a request. A schema enforced by the API is a much stronger guarantee.

But you may be on a model or server without it, or cleaning replies you already saved, or facing a reply cut off at the token limit. Then the text is yours to deal with.

## The regex trap

Cutting out the fenced part with a regex is easy, and it helps. The trailing commas are still there, though, so you add one more regex to delete them:

```python
import re

text = '{"summary": "the list shows [1, 2,]",}'
print(re.sub(r",\s*([\]}])", r"\1", text))
```

```
{"summary": "the list shows [1, 2]"}
```

Look inside the summary. The regex removed a comma that belonged to the text. No error, no warning, just data that quietly changed.

The regex does not know whether it is inside a string. A parser does, because it reads the text from the start and keeps track of where it is.

## Describe what the model really sends

I maintain [Swiftlet](https://github.com/jmishra01/Swiftlet), a parsing library written in Rust with Python bindings. You describe the text in a grammar, and it does the reading.

```
pip install swiftlet
```

Here is JSON, with the model’s habits allowed for:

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

Read it from the top: a value is an object, an array, a string, a number or a constant. The `","?` lets a trailing comma through. Single quotes, `True`, `None`, bare keys and comments each take one line.

What it does not allow matters just as much. A `...` where a value should be, or a missing brace, is still an error.

## Cut, parse, build

Three small pieces finish the job. A regex finds the fenced block, the parser reads it, and a `Transformer` turns each rule into a Python value:

````python
import json
import re

from swiftlet import Swiftlet, Transformer

FENCE = re.compile(r"(?:```|''')[ \t]*\w*[ \t]*\n(.*?)(?:\n[ \t]*(?:```|''')|\Z)", re.S)

def extract(reply):
    """Cut the JSON out of the chat around it."""
    fenced = FENCE.search(reply)
    if fenced:
        return fenced[1]
    start, end = reply.find("{"), reply.rfind("}")
    return reply[start:end + 1] if 0 <= start < end else reply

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

def parse_reply(reply):
    return parser.parse(extract(reply), transformer=ToPython())
````

Give it the reply from your logs:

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

```
{'category': 'login', 'priority': 'high', 'tags': ['password', 'account']}
```

There is your ticket.

## Don’t repair what was never sent

Now the reply that ran out of tokens:

```
{
  "category": "login",
  "summary": "The user cannot
```

It is tempting to add the missing quote and brace. But then “The user cannot” goes into your database as a finished summary. Cannot what?

The parser raises a `ValueError` that points at the spot:

```
  "summary": "The user cannot
             ^
```

So send that back to the model and ask again. Check for your keys while you are there, since valid JSON can still be the wrong JSON:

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

Your prompt still says “Reply in JSON.” The model may still say “Sure!” first. Your program no longer minds, and when something is truly broken, it tells you.

## What’s next

- [Playground](https://jmishra01.github.io/Swiftlet/playground/): try the grammar in your browser. Paste only the JSON, since the chat around it is removed by the Python code, not the grammar.
- [Grammar reference](https://jmishra01.github.io/Swiftlet/grammar/): every rule, terminal and operator.
- [Python package](https://pypi.org/project/swiftlet/): installation and usage.
- [Source on GitHub](https://github.com/jmishra01/Swiftlet): the code and more examples.
