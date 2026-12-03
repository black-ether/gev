;; Sample Clojure fixture for rrg tier-2 tests.
;; Covers ns, defn, defmacro, and a string holding parens.
(ns example.greeter
  (:require [clojure.string :as str]))

;; Greet somebody by name.
(defn greet [name]
  (let [paren ") ( not a form ("]
    (str "Hello, " name "! " paren)))

(defn farewell
  "Say goodbye over two lines."
  [name]
  (str "Goodbye, " name))

(defmacro unless [test & body]
  (list 'if test nil (cons 'do body)))

(def greeting "Hello")
