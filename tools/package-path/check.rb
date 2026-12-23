require 'pathname'

# Verifies the captured outputs of the real-packaged TEBAKO_PACKAGE_PATH
# acceptance (spec 17 section 2.4, tamatebako/tebako#1304).
#
# Usage: ruby check.rb <work-dir> <package-extension>

work = ARGV.fetch(0)
ext = ARGV.fetch(1, '')
$work = work

def fail!(message)
  warn "FAIL: #{message}"
  Dir.glob(File.join($work, '*.out')).sort.each do |file|
    warn "---- #{File.basename(file)} ----"
    warn File.read(file)
  end
  exit 1
end

def field(file, key)
  return nil unless File.file?(file)

  line = File.readlines(file).map(&:chomp).reverse.find { |l| l.start_with?("#{key}=") }
  line&.split('=', 2)&.last
end

def canonical(path)
  File.realpath(path)
end

pkg = File.join(work, 'pkg', "slovoklad#{ext}")
inner = File.join(work, 'pkg', "inner#{ext}")
update = File.join(work, 'pkg', "update#{ext}")

checks = 0

def check(checks, name, got, want)
  if got == want
    puts "PASS: #{name}"
  else
    fail!("#{name}: got #{got.inspect}, want #{want.inspect}")
  end
  checks + 1
end

# 1. Normal launch: the canonical package path is exported, version v1.
normal = File.join(work, 'normal.out')
pkg_value = field(normal, 'PKG')
fail!('normal launch did not print PKG=') if pkg_value.nil?
fail!('normal launch exported an empty TEBAKO_PACKAGE_PATH') if pkg_value.empty?
checks = check(checks, 'normal launch reports the canonical package path',
               canonical(pkg_value), canonical(pkg))
checks = check(checks, 'normal launch runs the package entry (v1)',
               field(normal, 'VERSION'), 'v1')

# 2. Symlink launch: symlinks resolve to the real package file.
symlink_value = field(File.join(work, 'symlink.out'), 'PKG')
fail!('symlink launch exported an empty TEBAKO_PACKAGE_PATH') if symlink_value.nil? || symlink_value.empty?
checks = check(checks, 'symlink launch reports the canonical target, not the link',
               canonical(symlink_value), canonical(pkg))

# 3. Child inheritance: a child process inherits the same value, unchanged.
child_value = field(File.join(work, 'child.out'), 'CHILD_ENV')
checks = check(checks, 'child process inherits TEBAKO_PACKAGE_PATH unchanged',
               child_value, pkg_value)

# 4. Nested package override: the inner boot replaces the value with the
#    inner package path; the outer value was its own.
nested = File.join(work, 'nested.out')
outer_value = field(nested, 'PKG')
nested_value = field(nested, 'NESTED_PKG')
fail!('nested launch exported an empty outer TEBAKO_PACKAGE_PATH') if outer_value.nil? || outer_value.empty?
fail!('nested package reported no PKG=') if nested_value.nil? || nested_value.empty?
checks = check(checks, 'outer package keeps its own path while nesting',
               canonical(outer_value), canonical(pkg))
checks = check(checks, 'nested package boot overrides TEBAKO_PACKAGE_PATH with the inner path',
               canonical(nested_value), canonical(inner))
checks = check(checks, 'nested package ran the inner entry',
               field(nested, 'NESTED_VERSION'), 'inner')

# 5. Managed-run absence: the engine surface boots no package image, so
#    the driver sets the variable to the empty string (never nil, never
#    an inherited or runtime value).
managed = field(File.join(work, 'managed.out'), 'PKG')
fail!("managed run did not print PKG= (#{managed.inspect})") if managed.nil?
checks = check(checks, 'managed run sets TEBAKO_PACKAGE_PATH to the empty string',
               managed, '""')

# 6. Update-replacement smoke: v1 reports the target path, the file at that
#    path is replaced by v2, and v2 reports the same path.
u1 = File.join(work, 'update-v1.out')
u2 = File.join(work, 'update-v2.out')
u1_value = field(u1, 'PKG')
u2_value = field(u2, 'PKG')
fail!('update v1 exported an empty TEBAKO_PACKAGE_PATH') if u1_value.nil? || u1_value.empty?
fail!('update v2 exported an empty TEBAKO_PACKAGE_PATH') if u2_value.nil? || u2_value.empty?
checks = check(checks, 'update v1 reports the replacement target path',
               canonical(u1_value), canonical(update))
checks = check(checks, 'update v1 runs v1', field(u1, 'VERSION'), 'v1')
checks = check(checks, 'update v2 reports the same replacement target path',
               canonical(u2_value), canonical(update))
checks = check(checks, 'update v2 runs v2 after replacement', field(u2, 'VERSION'), 'v2')

puts "OK: #{checks} TEBAKO_PACKAGE_PATH assertions passed on #{RUBY_PLATFORM}"
