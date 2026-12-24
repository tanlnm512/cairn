SELECT sf.path,
       COALESCE(s.qualified_name, s.name),
       e.kind,
       e.line,
       e.column,
       COALESCE(e.ref_name, e.target_name, ''),
       COALESCE(tf.path, ''),
       COALESCE(t.qualified_name, t.name, ''),
       COALESCE(t.line_start, ''),
       e.resolution,
       COALESCE(e.resolution_basis, '')
FROM edges e
JOIN symbols s ON s.id = e.source_id
JOIN files sf ON sf.id = s.file_id
LEFT JOIN symbols t ON t.id = e.target_id
LEFT JOIN files tf ON tf.id = t.file_id
ORDER BY 1, 4, 5, 3, 2, 6, 7, 8, 9;
