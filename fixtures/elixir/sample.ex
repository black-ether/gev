# Sample Elixir fixture for rrg tier-1 tests.

defmodule Sample.Parser do
  @moduledoc """
  A tiny parser state holder.
  """

  defstruct src: "", pos: 0

  @doc """
  Create a parser over a string.
  """
  def new(src) do
    %__MODULE__{src: src}
  end

  @doc """
  Return the next token, or nil at end of input.
  """
  def next_token(%__MODULE__{src: src, pos: pos} = parser) do
    if pos >= String.length(src) do
      nil
    else
      token = String.at(src, pos)
      {token, %{parser | pos: pos + 1}}
    end
  end
end

defmodule Sample.Helpers do
  @doc "Double a number."
  def double(n) do
    n * 2
  end
end
