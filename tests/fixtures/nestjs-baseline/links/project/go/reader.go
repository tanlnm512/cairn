package store

import "strings"

func ReadAll(loader Loader, keys []string) string {
	var parts []string
	for _, key := range keys {
		parts = append(parts, loader.Load(key))
	}
	return strings.Join(parts, "\n")
}

func ReadConfig() string {
	disk := OpenDisk("/etc/app")
	return ReadAll(disk, []string{"config"})
}
