// Reads from clang's own tree who calls whom, for the units of a compile database: what the compiler has settled, instances of
// templates and implicit calls included. One line for each fact:
//   F id file first last flags name type     a function of ours (flags: d defined, v virtual, t template, l lambda, c extern "C")
//   E from to kind file line                 kind: call virtual builds ends names pattern
//   P from file line type                    a call through a pointer or a callable the compiler has no function for
//   U from file line name                    a call in a template that no type has settled here
//   O derived base                           an override
//   I id type                                a function whose address is taken
//   S file first last                        lines this unit does not compile
//   H file sha256                            a file of ours this unit reads
//   G space name offers id file line         c: a function exported under this C name; bound: a function registered beside this text
//                                            (then also: the variable it is put into, the function's type)
//   L from file line text                    a string written in the code
//   X from file line name                    a call of a function that is not ours, or of a value that can be called
//   N id file line kind name                 a type, field, constant or global of ours
//   R from id kind file line                 a use of it: writes, reads, type; builds: an object of the type is made
//   = hash                                   the lines behind it are one piece, all that is told of one function in one file; without
//                                            any it is one that this program has written before
// Most of what a source tells stands in headers, and others have told it already. G, L and X are written only with `against`.
#include "files.h"
#include "library.h"
#include "clang/AST/ASTConsumer.h"
#include "clang/AST/ASTContext.h"
#include "clang/AST/Mangle.h"
#include "clang/AST/RecursiveASTVisitor.h"
#include "clang/CodeGen/CodeGenAction.h"
#include "clang/Frontend/CompilerInstance.h"
#include "clang/Frontend/FrontendAction.h"
#include "clang/Frontend/MultiplexConsumer.h"
#include "clang/Lex/MacroArgs.h"
#include "clang/Lex/MacroInfo.h"
#include "clang/Lex/PPCallbacks.h"
#include "clang/Lex/Preprocessor.h"
#include "clang/Tooling/CompilationDatabase.h"
#include "clang/Tooling/JSONCompilationDatabase.h"
#include "clang/Tooling/Tooling.h"
#include "clang/UnifiedSymbolResolution/USRGeneration.h"
#include "llvm/ADT/DenseMap.h"
#include "llvm/ADT/StringExtras.h"
#include "llvm/ADT/StringSet.h"
#include "llvm/IR/DebugInfoMetadata.h"
#include "llvm/IR/InstrTypes.h"
#include "llvm/IR/LLVMContext.h"
#include "llvm/IR/Module.h"
#include "llvm/Support/ConvertUTF.h"
#include "llvm/Support/FileSystem.h"
#include "llvm/Support/InitLLVM.h"
#include "llvm/Support/MemoryBuffer.h"
#include "llvm/Support/Path.h"
#include "llvm/Support/SHA256.h"
#include "llvm/Support/VirtualFileSystem.h"
#include "llvm/Support/raw_ostream.h"
#include "llvm/Support/xxhash.h"
#include <algorithm>
#include <chrono>
#include <string>
#include <vector>

using namespace clang;

static std::unique_ptr<llvm::raw_fd_ostream> out;
static bool against = false; // also writes what clang's code generator calls, to hold the facts against

namespace {

class Reader : public RecursiveASTVisitor<Reader> {
  public:
    Reader(ASTContext& context, llvm::StringSet<>& lines) : ast_(context), sources_(context.getSourceManager()), lines_(lines), names_(context) {}

    bool shouldVisitTemplateInstantiations() const { return true; }
    bool shouldVisitImplicitCode() const { return true; }
    bool shouldWalkTypesOfTypeLocs() const { return false; }

    /// Everything, or with a library read before it what this source adds to that. The rest holds nothing of ours.
    void read(const Added& added, bool with_library) {
        TranslationUnitDecl* whole = ast_.getTranslationUnitDecl();
        if (!with_library) {
            TraverseDecl(whole);
            return;
        }
        std::vector<Decl*> own;
        for (Decl* one : whole->noload_decls()) {
            if (!one->isFromASTFile()) { own.push_back(one); }
        }
        ast_.setTraversalScope(own);
        TraverseDecl(whole);
        for (Decl* one : added.all) {
            for (Decl* each : one->redecls()) {
                TemplateSpecializationKind kind = TSK_Undeclared;
                if (const auto* function = dyn_cast<FunctionDecl>(each)) {
                    kind = function->getTemplateSpecializationKind();
                } else if (const auto* record = dyn_cast<ClassTemplateSpecializationDecl>(each)) {
                    kind = record->getSpecializationKind();
                } else if (const auto* variable = dyn_cast<VarTemplateSpecializationDecl>(each)) {
                    kind = variable->getSpecializationKind();
                }
                const bool instantiated = isa<FunctionDecl>(each) && isTemplateExplicitInstantiationOrSpecialization(kind) && kind != TSK_ExplicitSpecialization;
                if (!each->isFromASTFile() && (kind == TSK_Undeclared || kind == TSK_ImplicitInstantiation || instantiated)) { TraverseDecl(each); }
            }
        }
    }

    /// What a source of ours declares that the library has declared before it.
    std::string again;

    void say(const std::string& line) { lines_.insert(line); }
    /// What the server has no use for.
    void say_against(const std::string& line) { if (against) { say(line); } }

    const std::string& file_of(FileID id) {
        auto [at, fresh] = files_.try_emplace(id);
        if (fresh) {
            if (auto entry = sources_.getFileEntryRefForID(id)) {
                at->second = ours(entry->getName());
            }
        }
        return at->second;
    }

    std::pair<std::string, unsigned> place(SourceLocation where, bool declared = false) {
        if (used_.isValid() && !declared) { where = used_; }
        const auto [id, offset] = sources_.getDecomposedLoc(sources_.getFileLoc(where));
        const std::string& file = file_of(id);
        return {file, file.empty() ? 0U : sources_.getLineNumber(id, offset)};
    }

    /// The function as it is written: of an instance its template, of a lambda's call operator the operator.
    static const FunctionDecl* written(const FunctionDecl* function) {
        for (int i = 0; i < 8 && function; ++i) {
            const FunctionDecl* pattern = function->getTemplateInstantiationPattern(false);
            if (!pattern) {
                if (const auto* method = dyn_cast<CXXMethodDecl>(function)) {
                    pattern = method->getInstantiatedFromMemberFunction();
                }
            }
            if (!pattern || pattern == function) {
                break;
            }
            function = pattern;
        }
        if (function) {
            if (const FunctionDecl* body = function->getDefinition()) {
                function = body;
            }
        }
        return function;
    }

    static bool lambda(const FunctionDecl* function) {
        const auto* method = dyn_cast_or_null<CXXMethodDecl>(function);
        return method && method->getParent()->isLambda() && method->getOverloadedOperator() == OO_Call;
    }

    /// What the compiler adds to a lambda's class (its end, its copies): nobody wrote it and it runs no code of the lambda's.
    static bool closure_member(const FunctionDecl* function) {
        const auto* method = dyn_cast_or_null<CXXMethodDecl>(function);
        return method && method->getParent()->isLambda() && method->getOverloadedOperator() != OO_Call;
    }

    /// The name by which a fact names a function of ours; empty for one of others.
    /// Where a function ends. A coroutine whose whole body is a `try` is wrapped by clang in a block without a place, and the
    /// function then has no end of its own either.
    static SourceLocation last(const FunctionDecl* function) {
        const SourceLocation end = function->getSourceRange().getEnd();
        if (end.isValid() || !function->doesThisDeclarationHaveABody()) { return end; }
        const auto* coroutine = dyn_cast<CoroutineBodyStmt>(function->getBody());
        const auto* block = coroutine ? dyn_cast<CompoundStmt>(coroutine->getBody()) : nullptr;
        return block && !block->body_empty() ? block->body_back()->getEndLoc() : end;
    }

    const std::string& id(const FunctionDecl* given) {
        const FunctionDecl* function = written(given);
        if (against && given && !ast_.getDiagnostics().hasErrorOccurred() && mangled_.insert(given).second) {
            const std::string& own = id(given);
            if (!own.empty() && !given->isTemplated()) {
                for (const std::string& name : names_.getAllManglings(given)) { say("M\t" + name + "\t" + own); }
                say("M\t" + names_.getName(given) + "\t" + own);
            }
        }
        auto [at, fresh] = ids_.try_emplace(function);
        if (!fresh || !function) {
            return at->second;
        }
        if (function->getBuiltinID() != 0 || closure_member(function)) {
            return at->second; // the compiler's own, though it seems to stand where it is first used
        }
        const FunctionDecl* shown = function;
        auto [file, first] = place(shown->getLocation(), true);
        if (file.empty()) {
            return at->second;
        }
        llvm::SmallString<256> usr;
        if (index::generateUSRForDecl(shown, usr)) {
            usr = (file + ":" + std::to_string(first)).c_str();
        }
        std::string made = "cpp|" + usr.str().str();
        // Several programs give one name to different functions, and two may differ only in what they require: the place of the
        // first declaration of ours tells them apart, and is the same for every unit.
        for (const FunctionDecl* one = shown->getFirstDecl(); one;) {
            const auto [stands, line] = place(one->getLocation(), true);
            if (!stands.empty()) {
                made += "@@" + stands + ":" + std::to_string(line);
                break;
            }
            const FunctionDecl* next = nullptr;
            for (const FunctionDecl* other : shown->redecls()) {
                if (other->getPreviousDecl() == one) { next = other; }
            }
            one = next;
        }
        if (lambda(shown)) {
            made = "cpp|lambda@" + file + ":" + std::to_string(first) + ":" + std::to_string(sources_.getExpansionColumnNumber(shown->getLocation()));
        }
        ids_[function] = made;
        if (against) { say("W\t" + made + "\t" + file + "\t" + std::to_string(first)); }
        std::string flags;
        if (shown->isThisDeclarationADefinition()) { flags += 'd'; }
        if (const auto* method = dyn_cast<CXXMethodDecl>(shown); method && method->isVirtual()) { flags += 'v'; }
        if (shown->isTemplated()) { flags += 't'; }
        if (lambda(shown)) { flags += 'l'; }
        if (shown->isExternC()) { flags += 'c'; }
        if (shown->isImplicit()) { flags += 'i'; }
        if (shown->isDefaulted()) { flags += '='; }
        const auto [begin_file, begin] = place(shown->getSourceRange().getBegin(), true);
        const auto [end_file, end] = place(last(shown), true);
        std::string name;
        llvm::raw_string_ostream text(name);
        shown->printQualifiedName(text);
        say("F\t" + made + "\t" + file + "\t" + std::to_string(begin_file == file ? begin : first) + "\t" + std::to_string(end_file == file ? end : first) + "\t" +
            (flags.empty() ? "-" : flags) + "\t" + name + "\t" + shown->getType().getAsString(ast_.getPrintingPolicy()));
        if (shown->isExternC() && shown->isExternallyVisible() && shown->isThisDeclarationADefinition() && shown->getIdentifier()) {
            say_against("G\tc\t" + shown->getName().str() + "\toffers\t" + made + "\t" + file + "\t" + std::to_string(first));
        }
        if (const auto* method = dyn_cast<CXXMethodDecl>(shown)) {
            for (const CXXMethodDecl* base : method->overridden_methods()) {
                const std::string over = id(base);
                if (!over.empty()) {
                    say("O\t" + made + "\t" + over);
                }
            }
        }
        return ids_[function];
    }

    /// The function around: the innermost with a name; code outside any stands for its class or file.
    std::string from() {
        for (auto at = around_.rbegin(); at != around_.rend(); ++at) {
            if (!*at) {
                return {};
            }
            if (const auto* function = dyn_cast<FunctionDecl>(*at)) {
                if (lambda(function) || closure_member(function)) {
                    continue;
                }
                return id(function);
            }
        }
        return {};
    }

    /// A copy of plain bytes, or nothing at all: the compiler writes no call for it, and no code runs that could be changed.
    static bool trivial(const FunctionDecl* function) {
        const auto* method = dyn_cast<CXXMethodDecl>(function);
        if (isa<CXXDestructorDecl>(function)) { return method->getParent()->hasDefinition() && method->getParent()->hasTrivialDestructor(); }
        return method && method->isDefaulted() && method->isTrivial();
    }

    void edge(const FunctionDecl* to, const char* kind, SourceLocation where) {
        if (!to || trivial(to)) {
            return;
        }
        const std::string target = id(to);
        auto [file, line] = place(where);
        if (target.empty()) {
            if (!file.empty() && to->getIdentifier()) {
                say_against("X\t" + from() + "\t" + file + "\t" + std::to_string(line) + "\t" + to->getName().str());
            }
            return;
        }
        std::string source = from();
        if (source.empty()) {
            if (around_.empty() && file.empty()) {
                return;
            }
            // In a function of others: the standard library calling ours.
            const FunctionDecl* other = nullptr;
            for (auto at = around_.rbegin(); at != around_.rend() && *at && !other; ++at) {
                other = dyn_cast<FunctionDecl>(*at);
                if (lambda(other)) { other = nullptr; }
            }
            source = other ? "other:" + other->getQualifiedNameAsString() : "outside:" + file;
        }
        // In an instance of a template: this holds for some types it is made with, unless the template itself says the same.
        bool instance = false;
        for (const Decl* one : around_) {
            instance = instance || (one && cast<FunctionDecl>(one)->isTemplateInstantiation());
        }
        say("E\t" + source + "\t" + target + "\t" + kind + "\t" + (file.empty() ? "-" : file) + "\t" + std::to_string(line) + (instance ? "\ti" : "\t-"));
    }

    bool TraverseDecl(Decl* decl) {
        if (!decl) {
            return true;
        }
        const bool push = isa<FunctionDecl>(decl);
        if (push) {
            around_.push_back(decl);
            const auto* function = cast<FunctionDecl>(decl);
            if (again.empty() && !function->isFromASTFile() && !function->isTemplateInstantiation() && function->getFirstDecl()->isFromASTFile() && !place(function->getLocation(), true).first.empty()) {
                again = function->getQualifiedNameAsString();
            }
            if (function->isThisDeclarationADefinition() || !function->getDefinition()) {
                id(function);
            }
        }
        const bool on = RecursiveASTVisitor::TraverseDecl(decl);
        if (push) {
            around_.pop_back();
        }
        return on;
    }

    /// A default is written at the parameter or field, and runs in every function that leaves it to stand.
    bool TraverseParmVarDecl(ParmVarDecl* given) {
        const bool plain = !given->hasDefaultArg() || given->hasUnparsedDefaultArg();
        if (plain) { return RecursiveASTVisitor::TraverseParmVarDecl(given); }
        Expr* standing = given->hasUninstantiatedDefaultArg() ? given->getUninstantiatedDefaultArg() : given->getDefaultArg();
        VisitVarDecl(given);
        if (TypeSourceInfo* type = given->getTypeSourceInfo()) { TraverseTypeLoc(type->getTypeLoc()); }
        if (ast_.getTargetInfo().getCXXABI().areArgsDestroyedLeftToRightInCallee()) { hand(standing); }
        around_.push_back(nullptr);
        TraverseStmt(standing);
        around_.pop_back();
        return true;
    }

    bool TraverseFieldDecl(FieldDecl* field) {
        if (field->hasInClassInitializer()) { hand(field->getInClassInitializer()); }
        around_.push_back(nullptr);
        const bool on = RecursiveASTVisitor::TraverseFieldDecl(field);
        around_.pop_back();
        return on;
    }

    /// The default's calls count where it is taken, not where it is written.
    bool TraverseCXXDefaultArgExpr(CXXDefaultArgExpr* taken) {
        const SourceLocation outer = used_;
        if (used_.isInvalid()) { used_ = taken->getUsedLocation(); }
        const bool on = RecursiveASTVisitor::TraverseCXXDefaultArgExpr(taken);
        used_ = outer;
        return on;
    }

    bool TraverseCXXDefaultInitExpr(CXXDefaultInitExpr* taken) {
        const SourceLocation outer = used_;
        if (used_.isInvalid()) { used_ = taken->getUsedLocation(); }
        const bool on = RecursiveASTVisitor::TraverseCXXDefaultInitExpr(taken);
        used_ = outer;
        return on;
    }

    /// This value is made in the object it is for: no temporary is left here that would end.
    void hand(const Expr* value) {
        while (value) {
            value = value->IgnoreParens();
            if (const auto* passing = dyn_cast<CXXBindTemporaryExpr>(value)) {
                handed_.insert(passing);
                value = passing->getSubExpr();
            } else if (const auto* whole = dyn_cast<FullExpr>(value)) {
                value = whole->getSubExpr();
            } else if (const auto* cast = dyn_cast<CastExpr>(value); cast && (cast->getCastKind() == CK_NoOp || cast->getCastKind() == CK_ConstructorConversion || cast->getCastKind() == CK_UserDefinedConversion)) {
                value = cast->getSubExpr();
            } else if (const auto* either = dyn_cast<ConditionalOperator>(value)) {
                hand(either->getTrueExpr());
                value = either->getFalseExpr();
            } else if (const auto* two = dyn_cast<BinaryOperator>(value); two && two->getOpcode() == BO_Comma) {
                value = two->getRHS();
            } else if (const auto* taken = dyn_cast<CXXDefaultArgExpr>(value)) {
                value = taken->getExpr();
            } else if (const auto* left = dyn_cast<CXXDefaultInitExpr>(value)) {
                value = left->getExpr();
            } else if (const auto* list = dyn_cast<InitListExpr>(value); list && !list->getType()->isVoidType()) {
                for (const Expr* one : list->inits()) { hand(one); }
                return;
            } else {
                return;
            }
        }
    }

    // Beside what an expression means clang keeps it as it was written, and both hold the same parts. Only what it means is read.

    bool TraverseInitListExpr(InitListExpr* list) {
        InitListExpr* means = list->isSemanticForm() || !list->getSemanticForm() ? list : list->getSemanticForm();
        if (means->getType()->isVoidType()) {
            // Braces in a template, for a type that is not settled: who ends what is in them is told by its instances.
            for (const Expr* one : means->inits()) { hand(one); }
        }
        VisitInitListExpr(means);
        for (Stmt* one : means->children()) { TraverseStmt(one); }
        return true;
    }

    bool TraverseCoreturnStmt(CoreturnStmt* back) {
        // What gives nothing is not handed to the promise, and stands beside its call.
        const bool beside = !back->getPromiseCall() || (back->getOperand() && back->getOperand()->getType()->isVoidType());
        if (beside) { TraverseStmt(back->getOperand()); }
        return TraverseStmt(back->getPromiseCall());
    }

    bool TraverseCoawaitExpr(CoawaitExpr* waits) { return suspends(waits); }
    bool TraverseCoyieldExpr(CoyieldExpr* waits) { return suspends(waits); }

    bool suspends(CoroutineSuspendExpr* waits) {
        TraverseStmt(waits->getCommonExpr());
        for (Expr* one : {waits->getReadyExpr(), waits->getSuspendExpr(), waits->getResumeExpr()}) { TraverseStmt(one); }
        return true;
    }

    bool VisitReturnStmt(ReturnStmt* back) {
        hand(back->getRetValue());
        if (const VarDecl* kept = back->getNRVOCandidate(); kept && kept->isNRVOVariable()) {
            // The variable is made in the caller's object from the start: nothing is moved.
            const Expr* value = back->getRetValue();
            while (const auto* whole = dyn_cast<FullExpr>(value)) { value = whole->getSubExpr(); }
            if (const auto* passing = dyn_cast<CXXBindTemporaryExpr>(value)) { value = passing->getSubExpr(); }
            handed_.insert(value);
        }
        return true;
    }

    bool dataTraverseStmtPre(Stmt* statement) { return !left_out_.count(statement); }

    /// What a coroutine hands back is made in its caller's object.
    bool VisitCoroutineBodyStmt(CoroutineBodyStmt* body) {
        hand(body->getReturnValueInit());
        if (!ast_.getLangOpts().CXXExceptions) { left_out_.insert(body->getExceptionHandler()); }
        return true;
    }

    /// An argument given by value ends in the function called on Windows, and here elsewhere.
    template <typename Call> void hand_arguments(const Call* call) {
        if (!ast_.getTargetInfo().getCXXABI().areArgsDestroyedLeftToRightInCallee()) { return; }
        for (const Expr* one : call->arguments()) { hand(one); }
    }

    bool TraverseLambdaExpr(LambdaExpr* expression) {
        edge(expression->getCallOperator(), "lambda", expression->getBeginLoc());
        for (const Expr* held : expression->capture_inits()) { hand(held); }
        around_.push_back(expression->getCallOperator());
        const bool on = RecursiveASTVisitor::TraverseLambdaExpr(expression);
        around_.pop_back();
        return on;
    }

    static bool dependent(const Expr* expression) { return expression->isTypeDependent() || expression->isValueDependent() || expression->isInstantiationDependent(); }

    static std::string one_line(llvm::StringRef text) {
        std::string line;
        const auto* end = text.bytes_end();
        for (const auto* at = text.bytes_begin(); at != end; ++at) {
            if (const unsigned long more = llvm::getUTF8SequenceSize(at, end); more != 1) { // not ASCII; 0: no text at all
                if (more == 0) { line += "\\x" + llvm::utohexstr(*at, true, 2); continue; }
                line.append(reinterpret_cast<const char*>(at), more);
                at += more - 1;
                continue;
            }
            const char c = static_cast<char>(*at);
            if (c == '\\') { line += "\\\\"; }
            else if (c == '\t') { line += "\\t"; }
            else if (c == '\n') { line += "\\n"; }
            else if (c == '\r') { line += "\\r"; }
            else if (static_cast<unsigned char>(c) < 0x20) { line += "\\x" + llvm::utohexstr(static_cast<unsigned char>(c), true, 2); }
            else { line += c; }
        }
        return line;
    }

    /// The name of the function being compiled is text nobody wrote.
    bool TraversePredefinedExpr(PredefinedExpr*) { return true; }

    bool VisitStringLiteral(StringLiteral* text) {
        if (!against) { return true; }
        auto [file, line] = place(text->getBeginLoc());
        if (file.empty() || text->getLength() == 0) { return true; }
        std::string whole;
        if (text->getCharByteWidth() == 1) {
            whole = text->getString().str();
        } else {
            for (unsigned i = 0; i < text->getLength(); ++i) {
                const unsigned code = text->getCodeUnit(i);
                if (code < 0x80) { whole += static_cast<char>(code); } else { whole += "\\u" + llvm::utohexstr(code, true, 4); }
            }
        }
        const std::string source = from();
        say_against("L\t" + (source.empty() ? "outside:" + file : source) + "\t" + file + "\t" + std::to_string(line) + "\t" + one_line(whole));
        return true;
    }

    /// The text a value is made from, when it is written out here.
    static const StringLiteral* text_of(const Expr* value) {
        while (value) {
            value = value->IgnoreParenImpCasts();
            if (const auto* text = dyn_cast<StringLiteral>(value)) { return text; }
            if (const auto* whole = dyn_cast<FullExpr>(value)) { value = whole->getSubExpr(); }
            else if (const auto* passing = dyn_cast<CXXBindTemporaryExpr>(value)) { value = passing->getSubExpr(); }
            else if (const auto* cast = dyn_cast<CastExpr>(value)) { value = cast->getSubExpr(); }
            else if (const auto* made = dyn_cast<CXXConstructExpr>(value); made && made->getNumArgs() >= 1) { value = made->getArg(0); }
            else if (const auto* list = dyn_cast<InitListExpr>(value); list && list->getNumInits() == 1) { value = list->getInit(0); }
            else { return nullptr; }
        }
        return nullptr;
    }

    /// The one function a value holds: its address, or an object made around it.
    static const DeclRefExpr* function_of(const Expr* value) {
        while (value) {
            value = value->IgnoreParenImpCasts();
            if (const auto* use = dyn_cast<DeclRefExpr>(value)) { return isa<FunctionDecl>(use->getDecl()) ? use : nullptr; }
            if (const auto* taken = dyn_cast<UnaryOperator>(value); taken && taken->getOpcode() == UO_AddrOf) { value = taken->getSubExpr(); }
            else if (const auto* whole = dyn_cast<FullExpr>(value)) { value = whole->getSubExpr(); }
            else if (const auto* passing = dyn_cast<CXXBindTemporaryExpr>(value)) { value = passing->getSubExpr(); }
            else if (const auto* cast = dyn_cast<CastExpr>(value)) { value = cast->getSubExpr(); }
            else if (const auto* made = dyn_cast<CXXConstructExpr>(value); made && made->getNumArgs() >= 1) { value = made->getArg(0); }
            else if (const auto* list = dyn_cast<InitListExpr>(value); list && list->getNumInits() >= 1) { value = list->getInit(0); }
            else { return nullptr; }
        }
        return nullptr;
    }

    /// "name", function side by side, given to a call or making one object: the function is registered under that name.
    template <typename Values> void bound(const Values& values, const Expr* into) {
        const Expr* before = nullptr;
        for (const Expr* one : values) {
            if (before && one) {
                const StringLiteral* name = text_of(before);
                const DeclRefExpr* use = name && name->getCharByteWidth() == 1 ? function_of(one) : nullptr;
                if (use) {
                    const auto* function = cast<FunctionDecl>(use->getDecl());
                    const std::string target = id(function);
                    auto [file, line] = place(name->getBeginLoc());
                    std::string table = "-";
                    if (const auto* object = dyn_cast_or_null<DeclRefExpr>(into ? into->IgnoreParenImpCasts() : nullptr)) { table = object->getDecl()->getNameAsString(); }
                    if (!target.empty() && !file.empty()) {
                        say_against("G\tbound\t" + one_line(name->getString()) + "\toffers\t" + target + "\t" + file + "\t" + std::to_string(line) + "\t" + table + "\t" + function->getType().getCanonicalType().getAsString());
                    }
                }
            }
            before = one;
        }
    }

    bool VisitCallExpr(CallExpr* call) {
        const auto* on = dyn_cast<CXXMemberCallExpr>(call);
        bound(call->arguments(), on ? on->getImplicitObjectArgument() : nullptr);
        hand_arguments(call);
        const Expr* callee = call->getCallee()->IgnoreParenImpCasts();
        const FunctionDecl* to = call->getDirectCallee();
        if (to) {
            called_.insert(callee);
            const auto* method = dyn_cast<CXXMethodDecl>(to);
            const auto* member = dyn_cast<MemberExpr>(callee);
            const bool open = method && method->isVirtual() && !(member && member->hasQualifier()) && !method->hasAttr<FinalAttr>() && !method->getParent()->hasAttr<FinalAttr>();
            edge(to, open ? "virtual" : "call", call->getExprLoc());
            if (lambda(to)) {
                value_called(call, callee);
            } else if (to->getOverloadedOperator() == OO_Call && id(to).empty()) {
                // A callable of the standard library: what it holds is not known here.
                value_called(call, callee);
                auto [file, line] = place(call->getExprLoc());
                const std::string source = from();
                // One without any data holds nothing: it is what its type says.
                const auto* callable = call->getNumArgs() > 0 ? call->getArg(0)->getType().getNonReferenceType()->getAsCXXRecordDecl() : nullptr;
                const bool holds = callable && callable->hasDefinition() && !callable->isEmpty();
                if (!file.empty() && !source.empty() && holds) {
                    say("P\t" + source + "\t" + file + "\t" + std::to_string(line) + "\t" + call->getArg(0)->getType().getCanonicalType().getUnqualifiedType().getAsString());
                }
            }
            return true;
        }
        auto [file, line] = place(call->getExprLoc());
        const std::string source = from();
        if (file.empty() || source.empty()) {
            return true;
        }
        if (isa<CXXPseudoDestructorExpr>(callee) || call->getBuiltinCallee() != 0) {
            return true;
        }
        std::string name;
        if (const auto* lookup = dyn_cast<OverloadExpr>(callee)) {
            // An operator on values of unknown types is a call for clang only when it has seen one declared by then, also one of others
            // for types of theirs. Which headers came before must not matter, so only one of ours counts.
            const auto is_ours = [&](const NamedDecl* one) { return !place(one->getUnderlyingDecl()->getLocation(), true).first.empty(); };
            if (isa<CXXOperatorCallExpr>(call) && llvm::none_of(lookup->decls(), is_ours)) { return true; }
            name = lookup->getName().getAsString();
        } else if (const auto* scoped = dyn_cast<DependentScopeDeclRefExpr>(callee)) {
            name = scoped->getDeclName().getAsString();
        } else if (const auto* member = dyn_cast<CXXDependentScopeMemberExpr>(callee)) {
            name = member->getMember().getAsString();
        }
        if (!name.empty() || dependent(call)) {
            say("U\t" + source + "\t" + file + "\t" + std::to_string(line) + "\t" + (name.empty() ? "a value of a template's type" : name));
            return true;
        }
        QualType type = callee->getType();
        if (type == ast_.BoundMemberTy) {
            type = Expr::findBoundMemberType(callee);
        }
        if (!type.isNull()) {
            if (type->isPointerType() || type->isReferenceType()) {
                type = type->getPointeeType();
            }
            value_called(call, callee);
            say("P\t" + source + "\t" + file + "\t" + std::to_string(line) + "\t" + type.getCanonicalType().getAsString());
        }
        return true;
    }

    /// The written name of a value that is called: a lambda, a pointer, a parameter.
    void value_called(const CallExpr* call, const Expr* callee) {
        const Expr* value = callee;
        if (const auto* operated = dyn_cast<CXXOperatorCallExpr>(call); operated && operated->getNumArgs() > 0) {
            value = operated->getArg(0)->IgnoreParenImpCasts();
        }
        std::string name;
        if (const auto* use = dyn_cast<DeclRefExpr>(value)) {
            name = use->getDecl()->getNameAsString();
        } else if (const auto* member = dyn_cast<MemberExpr>(value)) {
            name = member->getMemberDecl()->getNameAsString();
        }
        auto [file, line] = place(value->getExprLoc());
        if (!name.empty() && !file.empty()) {
            say_against("X\t" + from() + "\t" + file + "\t" + std::to_string(line) + "\t" + name);
        }
    }

    static const NamedDecl* plain(const NamedDecl* thing) {
        if (const auto* variable = dyn_cast<VarDecl>(thing)) {
            if (const VarDecl* pattern = variable->getTemplateInstantiationPattern()) { return pattern; }
        }
        if (const auto* record = dyn_cast<CXXRecordDecl>(thing)) {
            if (const CXXRecordDecl* pattern = record->getTemplateInstantiationPattern()) { record = pattern; }
            return record->getDefinition() ? record->getDefinition() : record;
        }
        if (const auto* field = dyn_cast<FieldDecl>(thing)) {
            if (const auto* record = dyn_cast<CXXRecordDecl>(field->getParent())) {
                if (const CXXRecordDecl* pattern = record->getTemplateInstantiationPattern(); pattern && pattern != record) {
                    for (const FieldDecl* same : pattern->fields()) {
                        if (same->getFieldIndex() == field->getFieldIndex()) { return same; }
                    }
                }
            }
        }
        return thing;
    }

    void use(const NamedDecl* thing, const char* kind, SourceLocation where) {
        if (!thing) { return; }
        thing = plain(thing);
        auto [at, fresh] = things_.try_emplace(thing);
        if (fresh) {
            auto [file, line] = place(thing->getLocation(), true);
            llvm::SmallString<128> usr;
            if (!file.empty() && !index::generateUSRForDecl(thing, usr)) {
                at->second = "cpp|" + usr.str().str() + "@@" + file + ":" + std::to_string(line);
                const auto* whole = dyn_cast<TagDecl>(thing);
                const bool only_named = whole && !whole->isThisDeclarationADefinition();
                const char* sort = isa<FieldDecl>(thing) ? "field" : isa<EnumConstantDecl>(thing) ? "constant" : isa<TypeDecl>(thing) ? "type" : "global";
                say("N\t" + at->second + "\t" + file + "\t" + std::to_string(line) + "\t" + sort + "\t" + thing->getQualifiedNameAsString() + (only_named ? "\tnamed" : "\t-"));
            }
        }
        if (at->second.empty()) { return; }
        auto [file, line] = place(where);
        if (file.empty()) { return; }
        std::string source = from();
        say("R\t" + (source.empty() ? "outside:" + file : source) + "\t" + at->second + "\t" + kind + "\t" + file + "\t" + std::to_string(line));
    }

    bool VisitTypeLoc(TypeLoc written_type) {
        if (const auto tag = written_type.getAs<TagTypeLoc>()) {
            use(tag.getDecl(), "type", written_type.getBeginLoc());
        } else if (const auto alias = written_type.getAs<TypedefTypeLoc>()) {
            use(alias.getDecl(), "type", written_type.getBeginLoc());
        } else if (const auto given = written_type.getAs<TemplateSpecializationTypeLoc>()) {
            if (const TemplateDecl* made = given.getTypePtr()->getTemplateName().getAsTemplateDecl()) {
                use(dyn_cast_or_null<NamedDecl>(made->getTemplatedDecl()), "type", given.getTemplateNameLoc());
            }
        }
        return true;
    }

    bool VisitBinaryOperator(BinaryOperator* set) {
        if (set->isAssignmentOp()) { written_.insert(set->getLHS()->IgnoreParenImpCasts()); }
        return true;
    }

    bool VisitInitListExpr(InitListExpr* list) {
        hand(list);
        if (list->isSemanticForm()) {
            bound(list->inits(), nullptr);
            if (list->hasArrayFiller()) {
                hand(list->getArrayFiller());
                TraverseStmt(list->getArrayFiller());
            }
        }
        // {.field = value}, and values by their order.
        const InitListExpr* whole = list->isSemanticForm() ? list : list->getSemanticForm();
        if (!whole || !whole->getType()->isRecordType()) { return true; }
        const auto* record = whole->getType()->getAsRecordDecl();
        use(record, "builds", whole->getBeginLoc());
        unsigned i = 0;
        if (const auto* made = dyn_cast<CXXRecordDecl>(record)) { i = made->getNumBases(); }
        for (const FieldDecl* field : record->fields()) {
            if (field->isUnnamedBitField()) { continue; }
            if (i >= whole->getNumInits()) { break; }
            const Expr* value = whole->getInit(i++);
            if (value && !isa<ImplicitValueInitExpr>(value) && !isa<CXXDefaultInitExpr>(value)) { use(field, "writes", value->getBeginLoc()); }
        }
        return true;
    }

    bool VisitCXXParenListInitExpr(CXXParenListInitExpr* list) {
        for (const Expr* one : list->getInitExprs()) { hand(one); }
        return true;
    }

    bool VisitCXXThrowExpr(CXXThrowExpr* thrown) {
        hand(thrown->getSubExpr());
        return true;
    }

    bool VisitCXXConstructorDecl(CXXConstructorDecl* made) {
        for (const CXXCtorInitializer* one : made->inits()) {
            hand(one->getInit());
            if (one->isWritten() && one->getAnyMember()) { use(one->getAnyMember(), "writes", one->getSourceLocation()); }
        }
        return true;
    }

    void address(const FunctionDecl* function, SourceLocation where) {
        edge(function, "names", where);
        const std::string target = id(function);
        if (!target.empty()) {
            say("I\t" + target + "\t" + function->getType().getCanonicalType().getAsString());
        }
    }

    bool VisitDeclRefExpr(DeclRefExpr* use) {
        if (const auto* function = dyn_cast<FunctionDecl>(use->getDecl()); function && !called_.count(use)) {
            address(function, use->getLocation());
        } else if (const auto* value = use->getDecl(); isa<EnumConstantDecl>(value) || (isa<VarDecl>(value) && !cast<VarDecl>(value)->isLocalVarDeclOrParm())) {
            this->use(value, written_.count(use) ? "writes" : "reads", use->getLocation());
        }
        return true;
    }

    bool VisitMemberExpr(MemberExpr* use) {
        if (const auto* function = dyn_cast<FunctionDecl>(use->getMemberDecl()); function && !called_.count(use)) {
            address(function, use->getMemberLoc());
        } else if (!function) {
            this->use(use->getMemberDecl(), written_.count(use) ? "writes" : "reads", use->getMemberLoc());
        }
        return true;
    }

    bool VisitCXXConstructExpr(CXXConstructExpr* made) {
        if (handed_.count(made)) { return true; }
        if (!made->getConstructor()->isCopyOrMoveConstructor()) { use(made->getConstructor()->getParent(), "builds", made->getLocation()); }
        hand_arguments(made);
        bound(made->arguments(), nullptr);
        edge(made->getConstructor(), "builds", made->getLocation());
        return true;
    }

    bool VisitCXXInheritedCtorInitExpr(CXXInheritedCtorInitExpr* made) {
        edge(made->getConstructor(), "builds", made->getLocation());
        return true;
    }

    bool VisitCXXNewExpr(CXXNewExpr* made) {
        hand(made->getInitializer());
        edge(made->getOperatorNew(), "call", made->getBeginLoc());
        edge(made->getOperatorDelete(), "call", made->getBeginLoc());
        return true;
    }

    void ends(QualType type, SourceLocation where, bool deleted = false) {
        if (type.isNull() || type->isDependentType()) {
            return;
        }
        type = ast_.getBaseElementType(type);
        if (const auto* record = type->getAsCXXRecordDecl(); record && record->hasDefinition() && !record->hasTrivialDestructor()) {
            if (record->isLambda()) {
                // What a lambda holds ends where the lambda does.
                for (const FieldDecl* held : record->fields()) { ends(held->getType(), where); }
                return;
            }
            const CXXDestructorDecl* destructor = record->getDestructor();
            edge(destructor, deleted && destructor && destructor->isVirtual() && !record->isEffectivelyFinal() ? "virtual" : "ends", where);
        }
    }

    bool VisitCXXDeleteExpr(CXXDeleteExpr* gone) {
        edge(gone->getOperatorDelete(), "call", gone->getBeginLoc());
        ends(gone->getDestroyedType(), gone->getBeginLoc(), true);
        return true;
    }

    bool VisitCXXBindTemporaryExpr(CXXBindTemporaryExpr* passing) {
        if (handed_.count(passing)) { return true; }
        ends(passing->getType(), passing->getBeginLoc());
        return true;
    }

    bool VisitVarDecl(VarDecl* variable) {
        if (!isa<ParmVarDecl>(variable)) { hand(variable->getInit()); }
        if (!isa<ParmVarDecl>(variable) && !variable->isInitCapture() && !variable->isInvalidDecl() && !variable->getType()->isReferenceType() && !variable->getType()->isDependentType() &&
            (variable->hasLocalStorage() || variable->isThisDeclarationADefinition())) {
            // One that is kept ends with its thread or the program, not in the function it is written in.
            const bool kept = !variable->hasLocalStorage();
            if (kept) { around_.push_back(nullptr); }
            // One whose end is worked out while compiling needs no code.
            if (variable->needsDestruction(ast_) != QualType::DK_none) { ends(variable->getType(), variable->getLocation()); }
            if (kept) { around_.pop_back(); }
        } else if (const auto* given = dyn_cast<ParmVarDecl>(variable); given && !around_.empty()) {
            const auto* function = dyn_cast_or_null<FunctionDecl>(around_.back());
            if (function && ast_.getTargetInfo().getCXXABI().areArgsDestroyedLeftToRightInCallee() && function->isThisDeclarationADefinition()) {
                ends(given->getType(), given->getLocation());
            }
        }
        return true;
    }

    bool VisitCXXDestructorDecl(CXXDestructorDecl* destructor) {
        if (closure_member(destructor) || destructor->isDependentContext() || !destructor->isThisDeclarationADefinition()) {
            return true;
        }
        const CXXRecordDecl* record = destructor->getParent();
        for (const FieldDecl* field : record->fields()) {
            ends(field->getType(), field->getLocation());
        }
        for (const CXXBaseSpecifier& base : record->bases()) {
            if (const auto* parent = base.getType()->getAsCXXRecordDecl(); parent && parent->hasDefinition() && !parent->hasTrivialDestructor()) {
                edge(parent->getDestructor(), "ends", base.getBeginLoc());
            }
        }
        return true;
    }

  private:
    ASTContext& ast_;
    SourceManager& sources_;
    llvm::StringSet<>& lines_;
    std::map<FileID, std::string> files_;
    llvm::DenseMap<const FunctionDecl*, std::string> ids_;
    llvm::DenseSet<const FunctionDecl*> mangled_;
    ASTNameGenerator names_;
    llvm::DenseSet<const Expr*> handed_;
    llvm::DenseSet<const Stmt*> left_out_; // statements for which no code is made
    SourceLocation used_; // where a default written elsewhere is used
    llvm::DenseMap<const NamedDecl*, std::string> things_;
    llvm::DenseSet<const Expr*> written_;
    llvm::DenseSet<const Expr*> called_;
    std::vector<const Decl*> around_;
};

class Skipped : public PPCallbacks {
  public:
    Skipped(SourceManager& sources, llvm::StringSet<>& lines) : sources_(sources), lines_(lines) {}
    void SourceRangeSkipped(SourceRange range, SourceLocation) override {
        const PresumedLoc from = sources_.getPresumedLoc(range.getBegin(), false);
        const PresumedLoc to = sources_.getPresumedLoc(range.getEnd(), false);
        if (from.isInvalid() || to.isInvalid()) { return; }
        const std::string file = ours(from.getFilename());
        if (!file.empty()) {
            lines_.insert("S\t" + file + "\t" + std::to_string(from.getLine()) + "\t" + std::to_string(to.getLine()));
        }
    }
    /// Code given to a macro that leaves it out, as assert does in a release build.
    void MacroExpands(const Token&, const MacroDefinition& definition, SourceRange range, const MacroArgs* given) override {
        const MacroInfo* macro = definition.getMacroInfo();
        if (!macro || !given || macro->getNumParams() == 0) { return; }
        for (const IdentifierInfo* one : macro->params()) {
            for (const Token& token : macro->tokens()) {
                if (token.getIdentifierInfo() == one) { return; }
            }
        }
        SourceRangeSkipped(SourceRange(sources_.getExpansionLoc(range.getBegin()), sources_.getExpansionLoc(range.getEnd())), {});
    }
    /// The bytes as they were read, so a changed file is known without the clock.
    static const std::string& hash(const FileEntryRef& file, llvm::StringRef bytes) {
        static std::map<std::pair<std::string, std::pair<int64_t, int64_t>>, std::string> known; // headers come again in every unit
        std::string& made = known[{file.getName().str(), {file.getSize(), file.getModificationTime()}}];
        if (made.empty()) { made = llvm::toHex(llvm::SHA256::hash(llvm::arrayRefFromStringRef(bytes)), true); }
        return made;
    }
    void FileChanged(SourceLocation where, FileChangeReason reason, SrcMgr::CharacteristicKind, FileID) override {
        if (reason != EnterFile) { return; }
        const PresumedLoc at = sources_.getPresumedLoc(where, false);
        if (at.isInvalid()) { return; }
        const std::string file = ours(at.getFilename());
        const FileID id = sources_.getFileID(where);
        const auto entry = sources_.getFileEntryRefForID(id);
        if (!file.empty() && entry) { lines_.insert("H\t" + file + "\t" + hash(*entry, sources_.getBufferData(id))); }
    }

  private:
    SourceManager& sources_;
    llvm::StringSet<>& lines_;
};

class Consumer : public ASTConsumer {
  public:
    Consumer(llvm::StringSet<>& lines, bool with_library, std::string& why) : lines_(lines), with_library_(with_library), why_(why) {}
    ASTMutationListener* GetASTMutationListener() override { return with_library_ ? &added_ : nullptr; }
    /// Once it is known that a source has to be read alone, the rest of it is not compiled.
    bool HandleTopLevelDecl(DeclGroupRef group) override {
        if (with_library_ && why_.empty() && !group.isNull() && (*group.begin())->getASTContext().getDiagnostics().hasErrorOccurred()) { why_ = "it has errors"; }
        return why_.empty();
    }
    void HandleTranslationUnit(ASTContext& context) override {
        if (!why_.empty()) { return; }
        Reader reader(context, lines_);
        reader.read(added_, with_library_);
        if (!reader.again.empty()) { why_ = "it declares " + reader.again + " again"; }
    }

  private:
    llvm::StringSet<>& lines_;
    bool with_library_;
    std::string& why_;
    Added added_;
};

/// What was told of one source, for each of its commands: it can be compiled into several programs, each time in another way.
static std::vector<llvm::StringSet<>> told;
static bool is_whole = true;

/// The function and the file that a fact belongs to, as one text; empty for a line that is no such fact.
static std::string piece_of(llvm::StringRef line) {
    llvm::SmallVector<llvm::StringRef, 8> fields;
    line.split(fields, '\t', 5);
    const auto both = [](llvm::StringRef id, llvm::StringRef file) { return (id + "\t" + file).str(); };
    switch (line.front()) {
        case 'F': case 'P': case 'U': return both(fields[1], fields[2]);
        case 'E': case 'R': return both(fields[1], fields[4]);
        case 'N': return both("", fields[2]);
        case 'S': return both("", fields[1]);
        case 'O': case 'I': return both(fields[1], "");
        default: return {};
    }
}

static void write_lines(const llvm::StringSet<>& all) {
    if (against) {
        for (const auto& line : all) { *out << line.getKey() << '\n'; }
        return;
    }
    llvm::StringMap<std::vector<llvm::StringRef>> pieces;
    for (const auto& line : all) {
        const std::string piece = piece_of(line.getKey());
        if (piece.empty()) { *out << line.getKey() << '\n'; } else { pieces[piece].push_back(line.getKey()); }
    }
    static std::map<std::pair<uint64_t, uint64_t>, std::string> written; // a quick hash of each piece, and its name
    for (auto& piece : pieces) {
        auto& lines = piece.second;
        llvm::sort(lines);
        std::string text;
        for (const llvm::StringRef line : lines) { text += line; text += '\n'; }
        const llvm::XXH128_hash_t quick = llvm::xxh3_128bits(llvm::arrayRefFromStringRef(text));
        auto [at, fresh] = written.try_emplace({quick.high64, quick.low64});
        if (fresh) { at->second = llvm::toHex(llvm::SHA256::hash(llvm::arrayRefFromStringRef(text)), true); }
        *out << "=\t" << at->second << '\n';
        if (fresh) { *out << text; }
    }
}

/// Writes it as one unit. Left out are only the lines that no command compiles.
static void write_unit(const std::string& file) {
    if (told.empty()) { return; }
    if (told.size() == 1) {
        write_lines(told.front());
    } else {
        llvm::StringSet<> all;
        for (const auto& lines : told) {
            for (const auto& line : lines) {
                const llvm::StringRef text = line.getKey();
                const auto has = [&](const llvm::StringSet<>& others) { return others.contains(text); };
                if (!text.starts_with("S\t") || llvm::all_of(told, has)) { all.insert(text); }
            }
        }
        write_lines(all);
    }
    *out << "Z\t" << ours(file) << '\t' << (is_whole ? "whole" : "errors") << '\n';
    told.clear();
    is_whole = true;
}

class Action : public ASTFrontendAction {
  public:
    /// `why` says why a source has to be read again without the library it was given.
    Action(const Library* library, std::string& why) : library_(library), why_(why) {}
    bool BeginInvocation(CompilerInstance& compiler) override {
        if (library_ && compiler.getInvocation().computeContextHash() != library_->options) { library_ = nullptr; }
        if (library_) { compiler.getPreprocessorOpts().ImplicitPCHInclude = library_->path; }
        return true;
    }
    std::unique_ptr<ASTConsumer> CreateASTConsumer(CompilerInstance& compiler, llvm::StringRef) override {
        compiler.getPreprocessor().addPPCallbacks(std::make_unique<Skipped>(compiler.getSourceManager(), lines_));
        if (library_) { compiler.getPreprocessor().addPPCallbacks(std::make_unique<Same>(*library_, compiler.getPreprocessor(), why_)); }
        compiler.getFrontendOpts().SkipFunctionBodies = false;
        return std::make_unique<Consumer>(lines_, library_ != nullptr, why_);
    }
    void EndSourceFileAction() override {
        const bool has_errors = getCompilerInstance().getDiagnostics().hasErrorOccurred();
        if (library_ && has_errors && why_.empty()) { why_ = "it has errors"; }
        if (library_) {
            for (const auto& line : library_->lines) { lines_.insert(line.getKey()); }
        }
        told.push_back(std::move(lines_));
        is_whole &= !has_errors;
    }

  private:
    const Library* library_;
    std::string& why_;
    llvm::StringSet<> lines_;
};

/// Makes the actions of one kind, one for each command of a source.
template <typename Make> class Factory : public tooling::FrontendActionFactory {
  public:
    explicit Factory(Make make) : make_(std::move(make)) {}
    std::unique_ptr<FrontendAction> create() override { return make_(); }

  private:
    Make make_;
};

/// What clang's code generator calls for the same unit, before any optimisation: C caller callee, both by their linker names.
class Generated : public EmitLLVMOnlyAction {
  public:
    explicit Generated(llvm::LLVMContext* context) : EmitLLVMOnlyAction(context) {}
    bool BeginSourceFileAction(CompilerInstance& compiler) override {
        compiler.getCodeGenOpts().DisableLLVMPasses = true;
        compiler.getCodeGenOpts().OptimizationLevel = 0;
        compiler.getCodeGenOpts().setDebugInfo(llvm::codegenoptions::DebugLineTablesOnly);
        return EmitLLVMOnlyAction::BeginSourceFileAction(compiler);
    }
    void EndSourceFileAction() override {
        EmitLLVMOnlyAction::EndSourceFileAction();
        const std::unique_ptr<llvm::Module> module = takeModule();
        if (!module) { return; }
        llvm::StringSet<> lines;
        for (const llvm::Function& function : *module) {
            if (function.isDeclaration()) { continue; }
            const auto* stands = function.getSubprogram();
            lines.insert(("D\t" + function.getName() + "\t" + (stands ? ours(stands->getFilename()) : std::string()) + "\t" + llvm::Twine(stands ? stands->getLine() : 0)).str());
            for (const llvm::BasicBlock& block : function) {
                for (const llvm::Instruction& one : block) {
                    const auto* call = dyn_cast<llvm::CallBase>(&one);
                    const auto* to = call ? dyn_cast<llvm::Function>(call->getCalledOperand()->stripPointerCasts()) : nullptr;
                    if (!to || to->isIntrinsic()) { continue; }
                    const bool passing = call->getOperandBundle(llvm::LLVMContext::OB_funclet).has_value(); // runs only when an exception passes
                    const auto where = call->getDebugLoc();
                    lines.insert(("C\t" + function.getName() + "\t" + to->getName() + "\t" + (where ? ours(where->getFilename()) : std::string()) + "\t" + llvm::Twine(where ? where.getLine() : 0) + (passing ? "\tpassing" : "\t-")).str());
                }
            }
        }
        for (const auto& line : lines) { *out << line.getKey() << '\n'; }
    }
};

class GeneratedFactory : public tooling::FrontendActionFactory {
  public:
    std::unique_ptr<FrontendAction> create() override { return std::make_unique<Generated>(&context_); }

  private:
    llvm::LLVMContext context_;
};

/// Tells also the facts on what is ours in a library, which is mostly nothing.
class CompileAndTell : public Compile {
  public:
    using Compile::Compile;
    std::unique_ptr<ASTConsumer> CreateASTConsumer(CompilerInstance& compiler, llvm::StringRef file) override {
        compiler.getPreprocessor().addPPCallbacks(std::make_unique<Skipped>(compiler.getSourceManager(), library().lines));
        std::vector<std::unique_ptr<ASTConsumer>> both;
        both.push_back(std::make_unique<Tell>(library()));
        both.push_back(Compile::CreateASTConsumer(compiler, file));
        return std::make_unique<MultiplexConsumer>(std::move(both));
    }

  private:
    class Tell : public ASTConsumer {
      public:
        explicit Tell(Library& library) : library_(library) {}
        ASTMutationListener* GetASTMutationListener() override { return library_.below ? &added_ : nullptr; }
        void HandleTranslationUnit(ASTContext& context) override {
            if (!library_.lines.empty()) { Reader(context, library_.lines).read(added_, library_.below != nullptr); }
        }

      private:
        Library& library_;
        Added added_;
    };
};

/// Gives the sources of a run the libraries they go on from.
template <typename Run> class Share {
  public:
    using Given = std::map<std::string, std::shared_ptr<const Library>>;

    Share(Files& files, const Run& run) : files_(files), run_(run), reach_(files) {}

    Given all(const std::vector<std::string>& units) {
        if (units.size() < 2) { return {}; }
        std::map<std::string, std::vector<One>> groups;
        const auto only = llvm::makeIntrusiveRefCnt<OursOnly>(llvm::IntrusiveRefCntPtr<llvm::vfs::FileSystem>(&files_));
        for (const std::string& unit : units) {
            std::vector<Wanted> found;
            Factory scan([&] { return std::make_unique<Scan>(found, reach_); });
            run_(unit, scan, only);
            if (!found.empty()) { groups[found.front().options].push_back({unit, std::move(found.front().headers)}); }
        }
        for (const auto& [options, group] : groups) { split(options, group, nullptr); }
        return std::move(given_);
    }

  private:
    struct One {
        std::string unit;
        std::set<std::string> headers;
    };

    /// To compile a megabyte of the library takes about as long as to write a tree down.
    static constexpr uint64_t kWorthwhile = 1 << 20;

    /// The bytes that these headers lead to beside what is compiled already.
    uint64_t bytes(const std::set<std::string>& headers, const Library* below) const {
        Reach::All all;
        for (const std::string& header : headers) {
            const Reach::All& of = reach_.of(header);
            all.insert(of.begin(), of.end());
        }
        uint64_t sum = 0;
        for (const auto& [name, size] : all) {
            if (!below || !below->found.contains(name)) { sum += size; }
        }
        return sum;
    }

    /// Compiles what all of the group include, and then on top of that for a part of it what this part shares.
    void split(const std::string& options, const std::vector<One>& group, std::shared_ptr<const Library> below) {
        if (group.size() < 2) {
            if (below && !group.empty()) { given_[group.front().unit] = below; }
            return;
        }
        std::set<std::string> common = group.front().headers;
        std::map<std::string, size_t> times;
        for (const One& one : group) {
            for (const std::string& header : one.headers) { ++times[header]; }
        }
        for (const auto& [header, count] : times) {
            if (count < group.size()) { common.erase(header); }
        }
        if (bytes(common, below.get()) * (group.size() - 1) > kWorthwhile) {
            auto made = std::make_shared<Library>();
            if (below) { *made = *below; }
            made->path.clear();
            made->below = below;
            made->options = options;
            made->headers = common;
            Factory compile([&] { return std::make_unique<CompileAndTell>(*made, files_); });
            run_(group.front().unit, compile, llvm::IntrusiveRefCntPtr<llvm::vfs::FileSystem>(&files_));
            // One that has errors is not for these sources. They will tell of the errors.
            if (!made->path.empty()) { below = made; }
        }
        const std::string* most = nullptr;
        uint64_t saved = kWorthwhile;
        for (const auto& [header, count] : times) {
            if (count < 2 || count == group.size()) { continue; }
            const uint64_t saves = bytes({header}, below.get()) * (count - 1);
            if (saves > saved) { most = &header; saved = saves; }
        }
        if (!most) {
            if (below) {
                for (const One& one : group) { given_[one.unit] = below; }
            }
            return;
        }
        std::vector<One> with;
        std::vector<One> without;
        for (const One& one : group) { (one.headers.count(*most) ? with : without).push_back(one); }
        split(options, with, below);
        split(options, without, below);
    }

    Files& files_;
    const Run& run_;
    Reach reach_;
    Given given_;
};

} // namespace

// facts <folder of the database> <root> <out> <number> <of> [<part of the path>] [against]: every of-th unit from number on
// facts <folder of the database> <root> <out> these <file> [<built> <kept>]: the units named in this file, one in a line, by their
// path from the root. Given another tree that was built, and a file with the names git keeps in the root, one in a line, whatever
// else is not in the root is taken from there.
int main(int count, char** words) {
#ifdef _WIN32
    llvm::InitLLVM init(count, words); // Take the Unicode command line as UTF-8, as LLVM's file functions expect.
#endif
    if (count < 6) {
        llvm::errs() << "needs: folder of the compile database, root, output, then number and of, or these and a list\n";
        return 2;
    }
    std::string why;
    auto base = tooling::JSONCompilationDatabase::loadFromDirectory(words[1], why);
    if (!base) { llvm::errs() << why << '\n'; return 1; }
    home = words[2];
    root = llvm::StringRef(home).lower();
    std::error_code failed;
    out = std::make_unique<llvm::raw_fd_ostream>(words[3], failed);
    if (failed) { llvm::errs() << words[3] << ": " << failed.message() << '\n'; return 1; }
    auto adjusted = tooling::inferMissingCompileCommands(std::move(base));
    std::vector<std::string> units;
    if (std::string(words[4]) == "these") {
        auto list = llvm::MemoryBuffer::getFile(words[5]);
        if (!list) { llvm::errs() << words[5] << ": " << list.getError().message() << '\n'; return 1; }
        llvm::SmallVector<llvm::StringRef> lines;
        (*list)->getBuffer().split(lines, '\n', -1, false);
        for (const llvm::StringRef line : lines) { units.push_back((llvm::Twine(words[2]) + line.trim()).str()); }
        if (count > 7) {
            auto names = llvm::MemoryBuffer::getFile(words[7]);
            if (!names) { llvm::errs() << words[7] << ": " << names.getError().message() << '\n'; return 1; }
            built = words[6];
            llvm::SmallVector<llvm::StringRef> all;
            (*names)->getBuffer().split(all, '\n', -1, false);
            for (const llvm::StringRef name : all) { kept.push_back(name.trim().lower()); }
        }
    } else {
        const int number = std::stoi(words[4]);
        const int of = std::stoi(words[5]);
        const std::string filter = count > 6 ? words[6] : "";
        against = count > 7 && std::string(words[7]) == "against";
        int n = 0;
        for (const std::string& file : adjusted->getAllFiles()) {
            std::string path = file;
            std::replace(path.begin(), path.end(), '\\', '/');
            if (path.find(filter) != std::string::npos && n++ % of == number) { units.push_back(file); }
        }
    }
    int bad = 0;
    const auto files = llvm::makeIntrusiveRefCnt<Files>();
    const auto run_on = [&adjusted](const std::string& file, tooling::ToolAction& action, llvm::IntrusiveRefCntPtr<llvm::vfs::FileSystem> on) {
        tooling::ClangTool tool(*adjusted, {file}, std::make_shared<PCHContainerOperations>(), std::move(on));
        return tool.run(&action);
    };
    const auto run = [&](const std::string& file, tooling::ToolAction& action) { return run_on(file, action, files); };
    const auto libraries = Share(*files, run_on).all(against ? std::vector<std::string>() : units);
    for (const std::string& file : units) {
        const auto start = std::chrono::steady_clock::now();
        const auto shared = libraries.find(file);
        std::string why;
        const auto read = [&](const Library* library) {
            Factory all([&] { return std::make_unique<Action>(library, why); });
            return run(file, all);
        };
        int code = read(shared == libraries.end() ? nullptr : shared->second.get());
        if (code != 0 && why.empty() && shared != libraries.end()) { why = "the library was not loaded"; }
        if (!why.empty()) {
            llvm::errs() << "read alone, for " << why << ": " << ours(file) << '\n';
            told.clear();
            why.clear();
            is_whole = true;
            code = read(nullptr);
        }
        write_unit(file);
        bad += code != 0;
        if (against && code == 0) {
            GeneratedFactory generated;
            run(file, generated);
        }
        const auto took = std::chrono::duration_cast<std::chrono::milliseconds>(std::chrono::steady_clock::now() - start).count();
        *out << "T\t" << ours(file) << '\t' << took << '\t' << code << '\n';
        out->flush();
        // The server withdraws a list when a later source is needed at once.
        if (units.size() > 1 && llvm::StringRef(words[4]) == "these" && !llvm::sys::fs::exists(words[5])) { break; }
    }
    llvm::errs() << units.size() << " units, " << bad << " with errors\n";
    return 0;
}
