extension Array {
    func quickSorted() -> [Element] {
        var copy = self
        copy.quickSort()
        return copy
    }
}

// Use the following code to test it:
// var numbers = [3, 1, 2]
// debugPrint(numbers.quickSorted())
//
// numbers.quickSort()
// debugPrint(numbers)
