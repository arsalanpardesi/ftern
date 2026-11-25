(comment) @comment
(block_comment) @comment
(decl_keyword) @keyword
(keyword) @keyword
(type) @type
(declaration (decl_keyword) . (identifier) @function)
(declaration (decl_keyword) . (quoted_name) @function)
(call function: (identifier) @function.call)
(string) @string
(quoted_name) @variable
(number) @number
(date) @number
(period_literal) @constant
(operator) @operator
(punctuation) @punctuation.delimiter
