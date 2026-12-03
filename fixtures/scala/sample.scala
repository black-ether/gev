// Sample Scala fixture for rrg tier-1 tests.
package sample

/** A tiny parser state holder. */
class Parser(src: String) {
  private var pos = 0

  /** Return the next token, or empty at end of input. */
  def nextToken(): String = {
    if (pos >= src.length) {
      ""
    } else {
      val tok = src(pos).toString
      pos += 1
      tok
    }
  }
}

object Main {
  def main(args: Array[String]): Unit = {
    val p = new Parser("hello")
    println(p.nextToken())
  }
}
