// Sample C++ fixture for rrg tier-1 tests.
#include <string>
#include <vector>

namespace sample {

// A tiny parser state holder.
class Parser {
public:
    explicit Parser(std::string src)
        : src_(std::move(src)) {}

    // Return the next token, or empty at end of input.
    std::string next_token() {
        if (pos_ >= src_.size()) {
            return {};
        }
        return std::string(1, src_[pos_++]);
    }

private:
    std::string src_;
    std::size_t pos_ = 0;
};

template <typename T>
T doubled(T value) {
    return value + value;
}

} // namespace sample
