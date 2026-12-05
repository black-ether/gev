=begin
Ruby block comment.
It spans two lines.
=end
puts "hello"

# Load the configuration.
config = load_config

  =begin
  Indented =begin is not a Ruby block comment.
  =end
puts "still code"
