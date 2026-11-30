// Sample Kotlin fixture for rrg tier-2 tests.
// Covers a class with methods, a string holding braces, and a
// triple-quoted string.
package example

// A tiny greeter.
class Greeter(private val name: String) {
    fun greet(): String {
        val brace = "} { not a block {"
        return "Hello, $name! $brace"
    }

    fun farewell(): String {
        val text = """
            A block string holding braces { } and
            more } text.
        """.trimIndent()
        return text
    }
}

fun main() {
    val g = Greeter("world")
    println(g.greet())
}
