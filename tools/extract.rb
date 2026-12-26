# Extracts the types, parameters and functions of an OpenVox repository, statically.
# Usage: ruby -EUTF-8:UTF-8 tools/extract.rb /path/to/openvox > crates/puppet-analysis/data/openvox9.json
require 'json'
require 'ripper'
root = ARGV[0]

# Reads the Ripper AST: no code of the repository is run.
def str_of(node)
  return nil unless node.is_a?(Array)
  case node[0]
  when :symbol_literal, :dyna_symbol, :string_literal, :string_content, :symbol, :args_add_block, :arg_paren, :paren
    node[1..].each { |c| s = str_of(c); return s if s }
    nil
  when :@ident, :@const, :@kw, :@tstring_content, :@op then node[1]
  end
end

def args_of(n)
  return [] unless n
  n = n[1] if n[0] == :arg_paren
  return [] unless n
  n = n[1] if n[0] == :args_add_block
  n.is_a?(Array) && n[0].is_a?(Array) ? n : []
end

def calls(node, &blk)
  return unless node.is_a?(Array)
  if node[0] == :method_add_block
    name, args, recv = call_info(node[1])
    if name
      yield name, args, node[2], recv
      return
    end
  end
  name, args, recv = call_info(node)
  if name
    yield name, args, nil, recv
    return
  end
  node.each { |c| calls(c, &blk) }
end

def call_info(n)
  return unless n.is_a?(Array)
  case n[0]
  when :command then [n[1][1], args_of(n[2]), nil]
  when :command_call then [n[3][1], args_of(n[4]), n[1]]
  when :method_add_arg
    name, _, recv = call_info(n[1])
    name && [name, args_of(n[2]), recv]
  when :fcall then [n[1][1], [], nil]
  when :call then n[3].is_a?(Array) ? [n[3][1], [], n[1]] : nil
  end
end

def literal_text(node)
  out = +''
  walk = ->(x) {
    next unless x.is_a?(Array)
    if x[0] == :@tstring_content then out << x[1]
    else x.each { |c| walk.(c) }
    end
  }
  walk.(node)
  out
end

def summary(text)
  text = text.to_s.strip.split(/\n\s*\n/).first.to_s.gsub(/\s+/, ' ').strip
  text.length > 240 ? text[0, 237] + '...' : text
end

def param_info(block)
  info = { 'doc' => '', 'values' => [] }
  calls(block) do |name, args, blk, _|
    case name
    when 'desc' then info['doc'] = summary(literal_text(args))
    when 'newvalue', 'newvalues', 'newaliasvalue'
      list = name == 'newvalues' ? args : args.first(1)
      list.each do |a|
        v = str_of(a)
        info['values'] << v if v && v =~ /\A[a-z_]+\z/
      end
    when 'isnamevar' then info['namevar'] = true
    end
  end
  info['values'].uniq!
  info
end

types = {}
meta = {}
files = Dir["#{root}/lib/puppet/type.rb", "#{root}/lib/puppet/type/**/*.rb"].sort
files.sort_by! { |f| f.count('/') }
add = lambda do |type, pname, args, blk, kind|
  info = blk ? param_info(blk) : { 'doc' => '', 'values' => [] }
  info['kind'] = kind
  info['namevar'] = true if args.any? { |a| a.inspect.include?('namevar') }
  types[type]['params'][pname] = info
end
body = lambda do |type, node|
  calls(node) do |name, args, blk, _|
    case name
    when 'newparam', 'newproperty', 'newcheck'
      p = str_of(args[0])
      add.(type, p, args, blk, name == 'newproperty' ? 'property' : 'param') if p
    when 'ensurable'
      info = blk ? param_info(blk) : { 'doc' => '', 'values' => [] }
      info['values'] = %w[present absent] if info['values'].empty?
      types[type]['params']['ensure'] = info.merge('kind' => 'property')
    when 'desc', '@doc' then types[type]['doc'] = summary(literal_text(args))
    end
  end
end
files.each do |f|
  ast = Ripper.sexp(File.read(f)) or next
  walk = lambda do |node|
    calls(node) do |name, args, blk, recv|
      if name == 'newtype'
        t = str_of(args[0])
        types[t] ||= { 'doc' => '', 'params' => {} }
        body.(t, blk)
      elsif name == 'newmetaparam'
        p = str_of(args[0])
        meta[p] = param_info(blk).merge('kind' => 'meta') if p
      elsif %w[newparam newproperty ensurable].include?(name) && recv
        rn, ra, _ = call_info(recv)
        t = rn == 'type' && str_of(ra[0])
        if t && types[t]
          if name == 'ensurable'
            info = blk ? param_info(blk) : { 'doc' => '', 'values' => [] }
            info['values'] = %w[present absent] | info['values']
            types[t]['params']['ensure'] = info.merge('kind' => 'property')
          else
            p = str_of(args[0]); add.(t, p, args, blk, name == 'newparam' ? 'param' : 'property') if p
          end
        end
      elsif blk
        walk.(blk)
      end
    end
  end
  # descend into module / class bodies
  walk.(ast)
  # newtype documentation assigned through @doc = "..."
  src = File.read(f)
  if (m = src.match(/newtype\(:(\w+)\)/)) && types[m[1]] && types[m[1]]['doc'].empty?
    if (d = src.match(/@doc\s*=\s*(?:<<[-~]?['"]?(\w+)['"]?.*?\n(.*?)\n\s*\1\b|"(.*?)(?<!\\)")/m))
      types[m[1]]['doc'] = summary(d[2] || d[3])
    end
  end
end
# "provider" exists implicitly as soon as a type has providers.
types.each do |name, t|
  next unless Dir.exist?("#{root}/lib/puppet/provider/#{name}")
  t['params']['provider'] ||= { 'doc' => "The specific backend to use for this resource.", 'kind' => 'param',
    'values' => Dir["#{root}/lib/puppet/provider/#{name}/*.rb"].map { |f| File.basename(f, '.rb') }.sort }
end
%w[component whit].each { |t| types.delete(t) }

functions = {}
Dir["#{root}/lib/puppet/functions/*.rb", "#{root}/lib/puppet/parser/functions/*.rb"].each do |f|
  name = File.basename(f, '.rb')
  src = File.read(f)
  next unless src =~ /create_function|newfunction/
  doc = src[/((?:^#.*\n)+)\s*Puppet::Functions\.create_function/, 1].to_s.gsub(/^# ?/, '')
  doc = src[/doc\s*(?::|=>)\s*<<[-~]?['"]?(\w+)['"]?.*?\n(.*?)\n\s*\1\b/m, 2].to_s if doc.strip.empty?
  doc = doc.lines.reject { |l| l =~ /frozen_string_literal|^\s*-\*-/ }.join
  functions[name] ||= summary(doc)
end

# Signatures: read in the "dispatch" blocks (or the method of the same name).
PARAM = { 'param' => '', 'required_param' => '', 'optional_param' => '?', 'repeated_param' => '*',
          'optional_repeated_param' => '*', 'required_repeated_param' => '+', 'block_param' => '&',
          'required_block_param' => '&', 'optional_block_param' => '&?' }
signatures = {}
Dir["#{root}/lib/puppet/functions/*.rb"].sort.each do |f|
  name = File.basename(f, '.rb')
  ast = Ripper.sexp(File.read(f)) or next
  list = []
  walk = lambda do |node|
    calls(node) do |call, args, blk, _|
      if call == 'dispatch'
        sig = { 'params' => [], 'returns' => nil }
        calls(blk) do |c, a, _, _|
          if PARAM.key?(c)
            texts = a.map { |x| literal_text(x) }
            if c.end_with?('block_param')
              pname = str_of(a.last) || 'block'
              type = a.size > 1 ? texts.first : 'Callable'
            else
              type = texts.first
              pname = str_of(a[1])
            end
            sig['params'] << [type.to_s.gsub(/\s+/, ' '), pname.to_s, PARAM[c]]
          elsif c == 'return_type'
            sig['returns'] = literal_text(a.first)
          end
        end
        list << sig
      elsif blk
        walk.(blk)
      end
    end
  end
  walk.(ast)
  if list.empty?
    ps = File.read(f)[/def #{Regexp.escape(name)}\(([^)]*)\)/, 1]
    if ps
      list << { 'params' => ps.split(',').map(&:strip).reject(&:empty?).map { |p|
        kind = p.start_with?('*') ? '*' : p.start_with?('&') ? '&' : p.include?('=') ? '?' : ''
        ['Any', p[/\w+/], kind] }, 'returns' => nil }
    end
  end
  signatures[name] = list unless list.empty?
end

# The functions of the old API do not declare their parameters: a list kept by hand.
LEGACY = {
  'create_resources' => 'String:type Hash:instances Hash:defaults?', 'digest' => 'String:value',
  'fail' => 'Any:message*', 'file' => 'String:path+', 'fqdn_rand' => 'Integer:max Any:seed*',
  'generate' => 'String:command Any:argument*', 'hiera' => 'String:key Any:default? Any:override?',
  'hiera_array' => 'String:key Any:default? Any:override?', 'hiera_hash' => 'String:key Any:default? Any:override?',
  'hiera_include' => 'String:key Any:default? Any:override?', 'inline_template' => 'String:template+',
  'md5' => 'String:value', 'realize' => 'Resource:reference+', 'sha1' => 'String:value', 'sha256' => 'String:value',
  'shellquote' => 'Any:argument*', 'sprintf' => 'String:format Any:argument*', 'tag' => 'String:name+',
  'tagged' => 'String:name+', 'template' => 'String:path+'
}
LEGACY.each do |name, spec|
  next unless functions.key?(name) && !signatures.key?(name)
  signatures[name] = [{ 'returns' => nil, 'params' => spec.split.map { |p|
    type, rest = p.split(':')
    mark = rest[/[?*+]$/]
    [type, rest.delete('?*+'), mark.to_s]
  } }]
end

version = File.read("#{root}/lib/puppet/version.rb")[/PUPPETVERSION = '([^']+)'/, 1]
puts JSON.generate('version' => version, 'types' => types, 'metaparams' => meta, 'functions' => functions, 'signatures' => signatures)
