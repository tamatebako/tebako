-- Build-time bridge for the local PDF preview of the JOSS paper: the
-- source uses the JOSS metadata shape (`authors` as a list of maps and
-- `affiliations`), while pandoc's default LaTeX template renders
-- `author`. This derives `author` from them without touching paper.md,
-- and names the bibliography section when the refs div is already in
-- the AST (the filter runs after citeproc in build.sh). The official
-- JOSS build uses its own template and reads the JOSS keys directly.
function Pandoc(doc)
  local authors = doc.meta.authors
  if authors and not doc.meta.author then
    local affmap = {}
    if doc.meta.affiliations then
      for _, a in ipairs(doc.meta.affiliations) do
        if a.index and a.name then
          affmap[pandoc.utils.stringify(a.index)] = pandoc.utils.stringify(a.name)
        end
      end
    end
    local list = pandoc.List()
    for _, a in ipairs(authors) do
      local name = a.name and pandoc.utils.stringify(a.name) or pandoc.utils.stringify(a)
      local line = name
      if a.affiliation then
        local names = {}
        for idx in pandoc.utils.stringify(a.affiliation):gmatch("[^,%s]+") do
          table.insert(names, affmap[idx] or idx)
        end
        if #names > 0 then
          line = line .. " (" .. table.concat(names, "; ") .. ")"
        end
      end
      list:insert(line)
    end
    doc.meta.author = list
  end

  local has_refs_heading = false
  for _, b in ipairs(doc.blocks) do
    if b.t == "Header" and b.identifier == "references" then
      has_refs_heading = true
    end
  end
  local blocks = pandoc.List()
  for _, b in ipairs(doc.blocks) do
    if not has_refs_heading and b.t == "Div" and b.identifier == "refs" then
      blocks:insert(pandoc.Header(1, "References"))
    end
    blocks:insert(b)
  end
  doc.blocks = blocks
  return doc
end
