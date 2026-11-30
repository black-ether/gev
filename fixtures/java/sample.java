// Sample Java fixture for rrg tier-1 tests.
package sample;

import java.util.List;

/**
 * A tiny parser state holder.
 */
public class Parser {
    private final String src;
    private int pos;

    public Parser(String src) {
        this.src = src;
    }

    /**
     * Return the next token, or null at end of input.
     */
    public String nextToken() {
        if (pos >= src.length()) {
            return null;
        }
        return String.valueOf(src.charAt(pos++));
    }

    public static void main(String[] args) {
        Parser p = new Parser("hello");
        System.out.println(p.nextToken());
    }
}
