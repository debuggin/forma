// What the C++ standard library says, read once for all sources of a run instead of once for each. Three fifths of the time of a
// source went into it.
//
// The sources of a run that are compiled with the same options share the headers of the library that each of them includes. These are
// compiled together first, and every source goes on from there. What only some of the sources share is compiled on top of that for
// them. The standard lets a program include these headers in any order, so nothing is different for a source, as long as
//   - it includes each of them itself, so that it sees no name it would not see alone;
//   - it changes no macro before them whose name they contain;
//   - their names lead it to the same files;
//   - it declares nothing again that they declare.
// Whether that is so is seen while the source is read. When it is not, or the source has errors, it is read again alone.
#pragma once
#include "files.h"
#include "clang/AST/ASTMutationListener.h"
#include "clang/Frontend/CompilerInstance.h"
#include "clang/Frontend/FrontendActions.h"
#include "clang/Lex/HeaderSearch.h"
#include "clang/Lex/PPCallbacks.h"
#include "clang/Lex/Preprocessor.h"
#include "clang/Lex/PreprocessorOptions.h"
#include "clang/Serialization/ASTWriter.h"
#include "llvm/ADT/DenseSet.h"
#include "llvm/ADT/StringSet.h"
#include <map>
#include <set>

namespace {

/// The headers of the C++ standard, of C in it, and those for the instructions of a processor.
bool is_library(llvm::StringRef name) {
    static const llvm::StringSet<> all = {
        "algorithm", "any", "array", "atomic", "barrier", "bit", "bitset", "cassert", "cctype", "cerrno", "cfenv", "cfloat", "charconv", "chrono",
        "cinttypes", "climits", "clocale", "cmath", "codecvt", "compare", "complex", "concepts", "condition_variable", "coroutine", "csetjmp",
        "csignal", "cstdarg", "cstddef", "cstdint", "cstdio", "cstdlib", "cstring", "ctime", "cuchar", "cwchar", "cwctype", "deque", "exception",
        "execution", "expected", "filesystem", "format", "forward_list", "fstream", "functional", "future", "generator", "initializer_list",
        "iomanip", "ios", "iosfwd", "iostream", "istream", "iterator", "latch", "limits", "list", "locale", "map", "mdspan", "memory",
        "memory_resource", "mutex", "new", "numbers", "numeric", "optional", "ostream", "print", "queue", "random", "ranges", "ratio", "regex",
        "scoped_allocator", "semaphore", "set", "shared_mutex", "source_location", "span", "spanstream", "sstream", "stack", "stacktrace",
        "stdexcept", "stdfloat", "stop_token", "streambuf", "string", "string_view", "syncstream", "system_error", "thread", "tuple",
        "type_traits", "typeindex", "typeinfo", "unordered_map", "unordered_set", "utility", "valarray", "variant", "vector", "version",
        "assert.h", "complex.h", "iso646.h", "stdalign.h", "stdatomic.h", "stdbool.h", "tgmath.h", "ctype.h", "errno.h", "fenv.h", "float.h", "inttypes.h", "limits.h", "locale.h", "math.h", "setjmp.h", "signal.h", "stdarg.h", "stddef.h",
        "stdint.h", "stdio.h", "stdlib.h", "string.h", "time.h", "uchar.h", "wchar.h", "wctype.h"};
    return all.contains(name) || name.ends_with("intrin.h");
}

struct Library {
    std::shared_ptr<const Library> below; // what was compiled before it and is a part of it
    std::string options;               // a hash of all that decides how a header is compiled
    std::set<std::string> headers;     // as they stand between < and >
    std::string path;                  // where its tree is found, once it is compiled
    llvm::StringMap<llvm::sys::fs::UniqueID> found; // to which file each name led that stands between < and > in it
    llvm::StringSet<> words;           // every name in it that a macro could have
    llvm::StringSet<> lines;           // the facts on files of ours in it: a project can put a header of its own before one of these
};

/// The headers of the library that one command includes from outside of it.
struct Wanted {
    std::string options;
    std::set<std::string> headers;
};

/// The file that a name between < and > leads to.
clang::OptionalFileEntryRef find(clang::Preprocessor& code, llvm::StringRef name) {
    return code.getHeaderSearchInfo().LookupFile(name, {}, true, nullptr, nullptr, {}, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr);
}

/// The files each header of the library leads to, with their sizes, by the spelling alone: it tells what is worth sharing.
class Reach {
  public:
    using All = std::map<std::string, uint64_t>;

    /// `where` finds a file by a name between < and >.
    template <typename Find> const All& of(llvm::StringRef header, const Find& find) {
        auto [at, fresh] = known_.try_emplace(header.str());
        if (!fresh) { return at->second; }
        All& all = at->second;
        std::vector<std::string> open{header.str()};
        std::set<std::string> asked;
        while (!open.empty()) {
            const std::string name = open.back();
            open.pop_back();
            if (!asked.insert(name).second) { continue; }
            const clang::OptionalFileEntryRef file = find(name);
            if (!file) { continue; }
            const auto status = files_->status(file->getName());
            all.emplace(name, status ? status->getSize() : 0);
            const std::vector<std::string>& more = included(*file);
            open.insert(open.end(), more.begin(), more.end());
        }
        return all;
    }

    const All& of(const std::string& header) const { return known_.at(header); }

  private:
    const std::vector<std::string>& included(const clang::FileEntryRef& file) {
        auto [at, fresh] = names_.try_emplace(file.getName());
        if (!fresh) { return at->second; }
        const auto text = files_->getBufferForFile(file.getName());
        if (!text) { return at->second; }
        llvm::StringRef rest = (*text)->getBuffer();
        while (!rest.empty()) {
            llvm::StringRef line;
            std::tie(line, rest) = rest.split('\n');
            line = line.ltrim();
            if (!line.consume_front("#")) { continue; }
            line = line.ltrim();
            if (!line.consume_front("include")) { continue; }
            line = line.ltrim();
            if (line.consume_front("<")) { at->second.push_back(line.split('>').first.str()); }
            else if (line.consume_front("\"")) { at->second.push_back(line.split('"').first.str()); }
        }
        return at->second;
    }

    Files* files_;
    std::map<std::string, All> known_;
    llvm::StringMap<std::vector<std::string>> names_;

  public:
    explicit Reach(Files& files) : files_(&files) {}
};

/// All but what is ours is empty: what is asked is only what our files include, and that takes some milliseconds.
class OursOnly : public llvm::vfs::ProxyFileSystem {
  public:
    using ProxyFileSystem::ProxyFileSystem;

    llvm::ErrorOr<llvm::vfs::Status> status(const llvm::Twine& path) override {
        auto status = ProxyFileSystem::status(path);
        if (!status || !status->isRegularFile() || !ours(path.str()).empty()) { return status; }
        return llvm::vfs::Status(status->getName(), status->getUniqueID(), status->getLastModificationTime(), 0, 0, 0, status->getType(), status->getPermissions());
    }

    llvm::ErrorOr<std::unique_ptr<llvm::vfs::File>> openFileForRead(const llvm::Twine& path) override {
        if (!ours(path.str()).empty()) { return ProxyFileSystem::openFileForRead(path); }
        auto is_there = status(path);
        if (!is_there) { return is_there.getError(); }
        return std::make_unique<Empty>(*is_there);
    }

  private:
    class Empty : public llvm::vfs::File {
      public:
        explicit Empty(llvm::vfs::Status status) : status_(std::move(status)) {}
        llvm::ErrorOr<llvm::vfs::Status> status() override { return status_; }
        llvm::ErrorOr<std::unique_ptr<llvm::MemoryBuffer>> getBuffer(const llvm::Twine& name, int64_t, bool, bool) override {
            return llvm::MemoryBuffer::getMemBuffer("", name.str());
        }
        std::error_code close() override { return {}; }

      private:
        llvm::vfs::Status status_;
    };
};

class Scan : public clang::PreprocessOnlyAction {
  public:
    Scan(std::vector<Wanted>& found, Reach& reach) : found_(found), reach_(reach) {}
    bool BeginInvocation(clang::CompilerInstance& compiler) override {
        found_.push_back({compiler.getInvocation().computeContextHash(), {}});
        return true;
    }
    bool BeginSourceFileAction(clang::CompilerInstance& compiler) override {
        compiler.getDiagnostics().setSuppressAllDiagnostics(true);
        compiler.getPreprocessor().addPPCallbacks(std::make_unique<Names>(found_.back().headers, reach_, compiler.getPreprocessor()));
        return true;
    }

  private:
    class Names : public clang::PPCallbacks {
      public:
        Names(std::set<std::string>& headers, Reach& reach, clang::Preprocessor& code) : headers_(headers), reach_(reach), code_(code) {}
        void InclusionDirective(clang::SourceLocation, const clang::Token&, llvm::StringRef name, bool is_angled, clang::CharSourceRange, clang::OptionalFileEntryRef file,
                                llvm::StringRef, llvm::StringRef, const clang::Module*, bool, clang::SrcMgr::CharacteristicKind) override {
            if (!is_angled || !file || !is_library(name) || !headers_.insert(name.str()).second) { return; }
            reach_.of(name, [&](llvm::StringRef other) { return find(code_, other); });
        }

      private:
        std::set<std::string>& headers_;
        Reach& reach_;
        clang::Preprocessor& code_;
    };
    std::vector<Wanted>& found_;
    Reach& reach_;
};

/// Compiles the headers of a library, with the options of a source that includes them.
class Compile : public clang::ASTFrontendAction {
  public:
    Compile(Library& library, Files& files) : library_(library), files_(files), tree_(std::make_shared<clang::PCHBuffer>()) {
        for (const std::string& header : library.headers) {
            if (!library.below || !library.below->headers.count(header)) { text_ += "#include <" + header + ">\n"; }
        }
    }

    bool PrepareToExecuteAction(clang::CompilerInstance& compiler) override {
        if (!library_.path.empty() || compiler.getInvocation().computeContextHash() != library_.options) { return false; }
        auto& inputs = compiler.getFrontendOpts().Inputs;
        const clang::InputKind kind = inputs.front().getKind();
        inputs.clear();
        inputs.emplace_back(llvm::MemoryBufferRef(text_, "library"), kind);
        compiler.getLangOpts().PCHInstantiateTemplates = true;
        if (library_.below) { compiler.getPreprocessorOpts().ImplicitPCHInclude = library_.below->path; }
        return true;
    }

    bool BeginSourceFileAction(clang::CompilerInstance& compiler) override {
        compiler.getLangOpts().CompilingPCH = true;
        compiler.getPreprocessor().addPPCallbacks(std::make_unique<Names>(library_));
        return true;
    }

    clang::TranslationUnitKind getTranslationUnitKind() override { return clang::TU_Prefix; }
    bool hasASTFileSupport() const override { return false; }

    std::unique_ptr<clang::ASTConsumer> CreateASTConsumer(clang::CompilerInstance& compiler, llvm::StringRef) override {
        return std::make_unique<clang::PCHGenerator>(compiler.getPreprocessor(), compiler.getModuleCache(), "library", "", tree_, compiler.getCodeGenOpts(),
                                                     compiler.getFrontendOpts().ModuleFileExtensions, false, false);
    }

    void EndSourceFileAction() override {
        if (getCompilerInstance().getDiagnostics().hasErrorOccurred() || !tree_->IsComplete) { return; }
        for (const auto& word : getCompilerInstance().getPreprocessor().getIdentifierTable()) { library_.words.insert(word.getKey()); }
        // A folder that is there, or nobody looks for a file in it.
        llvm::SmallString<260> path(home + "forma." + std::to_string(reinterpret_cast<uintptr_t>(&library_)) + ".library");
        llvm::sys::path::native(path);
        library_.path = path.str().str();
        files_.put(library_.path, llvm::StringRef(tree_->Data.data(), tree_->Data.size()));
    }

  private:
    class Names : public clang::PPCallbacks {
      public:
        explicit Names(Library& library) : library_(library) {}
        void InclusionDirective(clang::SourceLocation, const clang::Token&, llvm::StringRef name, bool is_angled, clang::CharSourceRange, clang::OptionalFileEntryRef file,
                                llvm::StringRef, llvm::StringRef, const clang::Module*, bool, clang::SrcMgr::CharacteristicKind) override {
            if (is_angled && file) { library_.found.try_emplace(name, file->getUniqueID()); }
        }

      private:
        Library& library_;
    };
    Library& library_;
    Files& files_;
    std::shared_ptr<clang::PCHBuffer> tree_;
    std::string text_;

  protected:
    Library& library() { return library_; }
};

/// Watches whether a source sees of a library just what it would see alone. `why` says what is otherwise.
class Same : public clang::PPCallbacks {
  public:
    Same(const Library& library, clang::Preprocessor& code, std::string& why) : library_(library), code_(code), why_(why), left_(library.headers) {}

    void InclusionDirective(clang::SourceLocation, const clang::Token&, llvm::StringRef name, bool is_angled, clang::CharSourceRange, clang::OptionalFileEntryRef,
                            llvm::StringRef, llvm::StringRef, const clang::Module*, bool, clang::SrcMgr::CharacteristicKind) override {
        if (is_angled) { left_.erase(name.str()); }
        into_library_ = is_angled && is_library(name);
    }
    void FileChanged(clang::SourceLocation where, FileChangeReason reason, clang::SrcMgr::CharacteristicKind, clang::FileID) override {
        if (reason != EnterFile) { return; }
        const clang::SourceManager& sources = code_.getSourceManager();
        const clang::FileID file = sources.getFileID(where);
        if (file == sources.getMainFileID()) { same_files(); }
        if (into_library_ || within_.contains(sources.getFileID(sources.getIncludeLoc(file)))) { within_.insert(file); }
        into_library_ = false;
    }
    void MacroDefined(const clang::Token& name, const clang::MacroDirective*) override { changed(name); }
    void MacroUndefined(const clang::Token& name, const clang::MacroDefinition& before, const clang::MacroDirective*) override {
        // Many take away a name to be sure of it, and mostly there is none.
        if (before.getMacroInfo()) { changed(name); }
    }

    void EndOfMainFile() override {
        if (!left_.empty()) { say("it does not include " + *left_.begin()); }
    }

  private:
    void same_files() {
        for (const auto& one : library_.found) {
            const auto file = find(code_, one.getKey());
            if (!file || file->getUniqueID() != one.second) { say(("<" + one.getKey() + "> is another file for it").str()); }
        }
    }
    void changed(const clang::Token& name) {
        const clang::SourceManager& sources = code_.getSourceManager();
        const clang::SourceLocation where = name.getLocation();
        if (left_.empty() || sources.isWrittenInBuiltinFile(where) || sources.isWrittenInCommandLineFile(where)) { return; }
        // What headers of the library do to each other is their own affair.
        if (within_.contains(sources.getFileID(sources.getExpansionLoc(where)))) { return; }
        const llvm::StringRef word = name.getIdentifierInfo()->getName();
        if (library_.words.contains(word)) { say("it changes " + word.str() + " before " + *left_.begin()); }
    }
    void say(const std::string& what) { if (why_.empty()) { why_ = what; } }

    const Library& library_;
    clang::Preprocessor& code_;
    std::string& why_;
    std::set<std::string> left_; // not included yet
    bool into_library_ = false;
    llvm::DenseSet<clang::FileID> within_; // files that a header of the library has led to, and it itself
};

/// What a source adds to templates of the library stands in the library's own part of the tree. This keeps it, so that nobody has to
/// go through all of that part.
class Added : public clang::ASTMutationListener {
  public:
    std::vector<clang::Decl*> all;

    void AddedCXXTemplateSpecialization(const clang::ClassTemplateDecl* made, const clang::ClassTemplateSpecializationDecl* one) override { keep(made, one); }
    void AddedCXXTemplateSpecialization(const clang::VarTemplateDecl* made, const clang::VarTemplateSpecializationDecl* one) override { keep(made, one); }
    void AddedCXXTemplateSpecialization(const clang::FunctionTemplateDecl* made, const clang::FunctionDecl* one) override { keep(made, one); }

  private:
    void keep(const clang::Decl* made, const clang::Decl* one) {
        // The library's when it has declared the template first; a source can do that once more.
        if (made->getCanonicalDecl()->isFromASTFile()) { all.push_back(const_cast<clang::Decl*>(one)); }
    }
};

} // namespace
