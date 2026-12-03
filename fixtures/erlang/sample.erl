%% Sample Erlang fixture for rrg tier-1 tests.
-module(sample).
-export([new/1, next_token/1, double/1]).

%% Create a parser over a string.
new(Src) ->
    #{src => Src, pos => 0}.

%% Return the next token, or undefined at end of input.
next_token(#{src := Src, pos := Pos} = Parser) when Pos < length(Src) ->
    Token = lists:nth(Pos + 1, Src),
    {Token, Parser#{pos := Pos + 1}};
next_token(_Parser) ->
    undefined.

%% Double a number.
double(N) ->
    N * 2.
