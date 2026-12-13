;; A query call whose argument is built by concatenation.
(call_expression
  function: (member_expression property: (property_identifier) @method)
  arguments: (arguments (binary_expression operator: "+") @sql)
  (#eq? @method "query"))
