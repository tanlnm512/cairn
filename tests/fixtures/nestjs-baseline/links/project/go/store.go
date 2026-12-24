package store

type Loader interface {
	Load(key string) string
}

type DiskStore struct{ dir string }

func (d *DiskStore) Load(key string) string { return d.resolve(key) }

func (d *DiskStore) resolve(key string) string { return d.dir + "/" + key }

type MemStore struct{ rows map[string]string }

func (m *MemStore) Load(key string) string { return m.rows[key] }

func OpenDisk(dir string) *DiskStore { return &DiskStore{dir: dir} }
