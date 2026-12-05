//go:build windows && !(amd64 || arm64)

package tun

import "github.com/Rishi-Bhati/intermux/windows/engine/internal/journal"

type wfpHandle struct{}

func addWintunICMPFilters(luid uint64, j *journal.Journal) (*wfpHandle, error) {
	return &wfpHandle{}, nil
}

func (h *wfpHandle) Close(j *journal.Journal) {}
