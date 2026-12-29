// The files of the tree that is read, and which of them are ours.
#pragma once
#include "llvm/ADT/SmallString.h"
#include "llvm/ADT/StringExtras.h"
#include "llvm/ADT/StringMap.h"
#include "llvm/Support/MemoryBuffer.h"
#include "llvm/Support/Path.h"
#include "llvm/Support/VirtualFileSystem.h"
#include <algorithm>
#include <string>
#include <vector>

static std::string home; // the tree that is read, as it was given, with a last slash
static std::string root; // the same in lower case, forward slashes, with a last slash
/// Another tree, which was built, and what of the first folders or files below the root git keeps, in lower case. Whatever else is
/// not in this tree was made by the build and is there.
static std::string built;
static std::vector<std::string> kept;

static std::string ours(llvm::StringRef path) {
    std::string whole = path.str();
    std::replace(whole.begin(), whole.end(), '\\', '/');
    llvm::SmallString<260> clean(whole);
    llvm::sys::path::remove_dots(clean, true, llvm::sys::path::Style::posix);
    whole = clean.str().str();
    std::string small = llvm::StringRef(whole).lower();
    const size_t at = small.find(root);
    return at == std::string::npos ? std::string() : whole.substr(at + root.size());
}

namespace {

/// The files as this program has first found them. The sources of a project read the same headers, and look for them in the same
/// folders, so each is asked of the disk once. It gives the bytes, never the file mapped into memory: Windows lets nobody save a
/// file that is mapped, and a file that changes while it is mapped changes under the compiler.
/// What only a build makes is taken from the tree that was built when this one doesn't have it.
class Files : public llvm::vfs::ProxyFileSystem {
  public:
    Files() : ProxyFileSystem(llvm::vfs::getRealFileSystem()) {}

    llvm::ErrorOr<llvm::vfs::Status> status(const llvm::Twine& path) override {
        One& one = known(path);
        if (!one.status) { return one.status.getError(); }
        return llvm::vfs::Status::copyWithNewName(*one.status, path);
    }

    llvm::ErrorOr<std::unique_ptr<llvm::vfs::File>> openFileForRead(const llvm::Twine& path) override {
        One& one = known(path);
        if (!one.status) { return one.status.getError(); }
        if (!one.bytes) {
            auto file = ProxyFileSystem::openFileForRead(one.there.empty() ? path : llvm::Twine(one.there));
            if (!file) { return file.getError(); }
            // The state is that of the bytes, should the file have changed since it was first asked for.
            auto status = (*file)->status();
            auto bytes = (*file)->getBuffer(path, -1, true, true);
            if (!status || !bytes) { return status ? bytes.getError() : status.getError(); }
            one.status = *status;
            one.bytes = std::move(*bytes);
        }
        return std::make_unique<Read>(llvm::vfs::Status::copyWithNewName(*one.status, path), one.bytes->getBuffer());
    }

    /// A file that lies nowhere: whoever asks for this path gets these bytes.
    void put(llvm::StringRef path, llvm::StringRef bytes) {
        One& one = known_[path];
        one.status = llvm::vfs::Status(path, llvm::vfs::getNextVirtualUniqueID(), {}, 0, 0, bytes.size(), llvm::sys::fs::file_type::regular_file,
                                       llvm::sys::fs::perms::all_read);
        one.bytes = llvm::MemoryBuffer::getMemBufferCopy(bytes, path);
    }

  private:
    struct One {
        llvm::ErrorOr<llvm::vfs::Status> status = std::error_code();
        std::unique_ptr<llvm::MemoryBuffer> bytes;
        std::string there; // where it is, when that is another place
    };

    class Read : public llvm::vfs::File {
      public:
        Read(llvm::vfs::Status status, llvm::StringRef bytes) : status_(std::move(status)), bytes_(bytes) {}
        llvm::ErrorOr<llvm::vfs::Status> status() override { return status_; }
        llvm::ErrorOr<std::unique_ptr<llvm::MemoryBuffer>> getBuffer(const llvm::Twine& name, int64_t, bool, bool) override {
            return llvm::MemoryBuffer::getMemBuffer(bytes_, name.str());
        }
        std::error_code close() override { return {}; }

      private:
        llvm::vfs::Status status_;
        llvm::StringRef bytes_;
    };

    One& known(const llvm::Twine& path) {
        llvm::SmallString<260> whole;
        path.toVector(whole);
        // Two commands can be given in two folders.
        (void)makeAbsolute(whole);
        auto [at, fresh] = known_.try_emplace(whole);
        if (!fresh) { return at->second; }
        One& one = at->second;
        one.status = ProxyFileSystem::status(path);
        if (one.status || built.empty()) { return one; }
        const std::string below = ours(whole);
        const std::string first = llvm::StringRef(below).split('/').first.lower();
        if (!below.empty() && llvm::find(kept, first) == kept.end()) {
            one.there = built + below;
            one.status = ProxyFileSystem::status(one.there);
        }
        return one;
    }

    llvm::StringMap<One> known_;
};

} // namespace
