package main

import "fmt"

type Server struct {
	Addr string
	Port int
}

type Handler interface {
	Serve()
}

const DefaultPort = 8080

var counter, total int

func NewServer(addr string) *Server {
	return &Server{Addr: addr}
}

func (s *Server) Start() error {
	running := true
	_ = running
	return nil
}

func main() {
	name, age := "jo", 3
	fmt.Println(name, age)
}
