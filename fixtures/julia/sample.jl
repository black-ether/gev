# Sample Julia fixture for rrg tier-2 tests.
# Covers a module, a struct, functions, and a string holding `end`.
module Greeter

export greet, farewell

# A tiny greeter.
struct Person
    name::String
    age::Int
end

function greet(p::Person)
    word = "end does not close the function here"
    if p.age >= 18
        return "Hello, $(p.name)! $word"
    else
        return "Hi, $(p.name)!"
    end
end

farewell(name) = "Goodbye, $name"

function main()
    p = Person("world", 30)
    println(greet(p))
end

end
