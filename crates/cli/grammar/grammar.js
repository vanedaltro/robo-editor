// A grammar without rules: the scanner in src/colours.rs finds the words, with
// the same code as the desktop app. To make parser.c again, run this here with
// version 0.25 of the tool, and keep only src/parser.c and src/tree_sitter/parser.h:
//   tree-sitter generate --abi 14 grammar.js
module.exports = grammar({
  name: "solder",
  extras: (_) => [],
  // In the order of `NAMES` in src/colours.rs.
  externals: ($) => [$._start, $.comment, $.string, $.number, $.keyword, $.type, $.function, $.property, $._plain],
  rules: {
    file: ($) =>
      seq($._start, repeat(choice($.comment, $.string, $.number, $.keyword, $.type, $.function, $.property, $._plain))),
  },
});
