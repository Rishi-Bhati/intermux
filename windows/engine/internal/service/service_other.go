//go:build !windows

package service

import "errors"

func IsService() (bool, error) { return false, nil }

func Run(run RunFunc) error { return errors.New("services are only supported on Windows") }
