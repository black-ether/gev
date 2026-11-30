// Sample C# fixture for rrg tier-1 tests.
using System;
using System.Collections.Generic;

namespace Sample
{
    /// <summary>A tiny parser state holder.</summary>
    public class Parser
    {
        private readonly string _src;
        private int _pos;

        public Parser(string src)
        {
            _src = src;
        }

        /// <summary>Return the next token, or null at end.</summary>
        public string? NextToken()
        {
            if (_pos >= _src.Length)
            {
                return null;
            }
            return _src[_pos++].ToString();
        }
    }
}
