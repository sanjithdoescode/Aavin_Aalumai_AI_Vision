import React, { useState, useMemo } from 'react';
import {
  FileSpreadsheet,
  Download,
  Search,
  Filter,
  Eye,
  X,
  CheckCircle,
  AlertTriangle,
  ChevronLeft,
  ChevronRight,
} from 'lucide-react';
import type { CrateRecord } from '../types';

interface AuditLogProps {
  crates: CrateRecord[];
}

export const AuditLog: React.FC<AuditLogProps> = ({ crates }) => {
  const [searchTerm, setSearchTerm] = useState('');
  const [verdictFilter, setVerdictFilter] = useState<string>('all');
  const [selectedCrate, setSelectedCrate] = useState<CrateRecord | null>(null);
  const [currentPage, setCurrentPage] = useState(1);
  const pageSize = 15;

  const filteredCrates = useMemo(() => {
    return crates.filter((c) => {
      const matchSearch =
        c.crate_id.toLowerCase().includes(searchTerm.toLowerCase()) ||
        c.dominant_name.toLowerCase().includes(searchTerm.toLowerCase());

      const matchVerdict =
        verdictFilter === 'all'
          ? true
          : verdictFilter === 'pass'
          ? c.verdict_level === 'pass'
          : c.verdict_level !== 'pass';

      return matchSearch && matchVerdict;
    });
  }, [crates, searchTerm, verdictFilter]);

  const totalPages = Math.max(1, Math.ceil(filteredCrates.length / pageSize));
  const paginatedCrates = useMemo(() => {
    const start = (currentPage - 1) * pageSize;
    return filteredCrates.slice(start, start + pageSize);
  }, [filteredCrates, currentPage]);

  return (
    <div className="space-y-4">
      {/* Control Bar: Search, Filter & CSV Export */}
      <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-3 p-4 bg-white border border-sky-100 rounded-xl shadow-xs">
        <div className="flex flex-wrap items-center gap-3">
          {/* Search Box */}
          <div className="relative">
            <Search className="w-4 h-4 absolute left-3 top-2.5 text-slate-400" />
            <input
              type="text"
              placeholder="Search Crate ID or SKU..."
              value={searchTerm}
              onChange={(e) => {
                setSearchTerm(e.target.value);
                setCurrentPage(1);
              }}
              className="pl-9 pr-3 py-1.5 bg-slate-50 border border-slate-200 rounded-lg text-xs text-slate-900 placeholder-slate-400 focus:outline-none focus:border-sky-500 focus:ring-1 focus:ring-sky-500 w-56 font-mono"
            />
          </div>

          {/* Verdict Filter */}
          <div className="flex items-center gap-1.5 bg-slate-100 p-1 rounded-lg border border-slate-200 text-xs">
            <Filter className="w-3.5 h-3.5 text-slate-500 ml-1.5" />
            <button
              onClick={() => {
                setVerdictFilter('all');
                setCurrentPage(1);
              }}
              className={`px-2.5 py-1 rounded-md text-xs font-semibold transition ${
                verdictFilter === 'all'
                  ? 'bg-sky-500 text-white shadow-xs'
                  : 'text-slate-600 hover:text-slate-900'
              }`}
            >
              All ({crates.length})
            </button>
            <button
              onClick={() => {
                setVerdictFilter('pass');
                setCurrentPage(1);
              }}
              className={`px-2.5 py-1 rounded-md text-xs font-semibold transition ${
                verdictFilter === 'pass'
                  ? 'bg-emerald-600 text-white shadow-xs'
                  : 'text-slate-600 hover:text-slate-900'
              }`}
            >
              Passed
            </button>
            <button
              onClick={() => {
                setVerdictFilter('defect');
                setCurrentPage(1);
              }}
              className={`px-2.5 py-1 rounded-md text-xs font-semibold transition ${
                verdictFilter === 'defect'
                  ? 'bg-rose-600 text-white shadow-xs'
                  : 'text-slate-600 hover:text-slate-900'
              }`}
            >
              Defects
            </button>
          </div>
        </div>

        {/* CSV Export Button */}
        <a
          href="/api/export_csv"
          download
          className="flex items-center justify-center gap-1.5 px-3.5 py-1.5 rounded-lg text-xs font-semibold bg-emerald-600 hover:bg-emerald-500 text-white shadow-xs transition border border-emerald-600"
        >
          <Download className="w-3.5 h-3.5" />
          <span>Export Shift Audit CSV</span>
        </a>
      </div>

      {/* Audit Log Table */}
      <div className="bg-white border border-sky-100 rounded-xl overflow-hidden shadow-xs">
        <div className="overflow-x-auto">
          <table className="w-full text-left border-collapse text-xs">
            <thead>
              <tr className="bg-sky-50/60 text-slate-600 font-bold border-b border-sky-100 uppercase tracking-wider text-[11px]">
                <th className="py-3 px-4">Thumb</th>
                <th className="py-3 px-4">Crate ID</th>
                <th className="py-3 px-4">Time</th>
                <th className="py-3 px-4">Identified SKU</th>
                <th className="py-3 px-4 text-center">Packets</th>
                <th className="py-3 px-4 text-center">Volume</th>
                <th className="py-3 px-4 text-center">Value</th>
                <th className="py-3 px-4">Machine Verdict</th>
                <th className="py-3 px-4 text-right">Action</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-slate-100">
              {paginatedCrates.length > 0 ? (
                paginatedCrates.map((crate) => {
                  const isPass = crate.verdict_level === 'pass';
                  const thumbSrc = crate.thumbnail_url || crate.snapshot_url;

                  return (
                    <tr
                      key={crate.crate_id}
                      className="hover:bg-sky-50/40 transition group"
                    >
                      {/* Thumbnail with lazy load */}
                      <td className="py-2 px-4">
                        <img
                          src={thumbSrc}
                          alt={crate.crate_id}
                          loading="lazy"
                          decoding="async"
                          className="w-12 h-9 object-cover rounded bg-slate-100 border border-slate-200 cursor-pointer group-hover:border-sky-500 transition shadow-xs"
                          onClick={() => setSelectedCrate(crate)}
                        />
                      </td>

                      {/* Crate ID */}
                      <td className="py-2.5 px-4 font-mono font-bold text-slate-900">
                        {crate.crate_id}
                      </td>

                      {/* Timestamp */}
                      <td className="py-2.5 px-4 font-mono text-slate-500">
                        {crate.timestamp}
                      </td>

                      {/* Dominant SKU */}
                      <td className="py-2.5 px-4 text-slate-800 font-medium">
                        {crate.dominant_name}
                      </td>

                      {/* Packet Count vs Expected */}
                      <td className="py-2.5 px-4 text-center font-mono">
                        <span className="font-bold text-slate-900">
                          {crate.total_packets}
                        </span>
                        <span className="text-slate-400 text-[11px]">
                          /{crate.expected_packets}
                        </span>
                      </td>

                      {/* Volume (Liters) */}
                      <td className="py-2.5 px-4 text-center font-mono text-sky-700 font-bold">
                        {crate.total_liters.toFixed(1)}L
                      </td>

                      {/* Valuation */}
                      <td className="py-2.5 px-4 text-center font-mono text-amber-700 font-medium">
                        ₹{crate.total_value_rs}
                      </td>

                      {/* Verdict Pill */}
                      <td className="py-2.5 px-4">
                        <span
                          className={`inline-flex items-center gap-1 px-2.5 py-0.5 rounded text-[11px] font-semibold border ${
                            isPass
                              ? 'bg-emerald-50 text-emerald-700 border-emerald-300'
                              : 'bg-rose-50 text-rose-700 border-rose-300'
                          }`}
                        >
                          {isPass ? (
                            <CheckCircle className="w-3 h-3" />
                          ) : (
                            <AlertTriangle className="w-3 h-3" />
                          )}
                          <span>{crate.verdict}</span>
                        </span>
                      </td>

                      {/* Action */}
                      <td className="py-2.5 px-4 text-right">
                        <button
                          onClick={() => setSelectedCrate(crate)}
                          className="p-1.5 rounded-lg bg-sky-50 text-sky-700 hover:bg-sky-100 hover:text-sky-800 border border-sky-200 transition"
                          title="View High-Res Snapshot & Detailed Breakdown"
                        >
                          <Eye className="w-3.5 h-3.5" />
                        </button>
                      </td>
                    </tr>
                  );
                })
              ) : (
                <tr>
                  <td colSpan={9} className="py-10 text-center text-slate-400 font-medium">
                    No inspected crates matching current criteria.
                  </td>
                </tr>
              )}
            </tbody>
          </table>
        </div>

        {/* Pagination Bar */}
        <div className="flex items-center justify-between px-4 py-3 bg-white border-t border-sky-100 text-xs">
          <span className="text-slate-500 font-medium">
            Showing {(currentPage - 1) * pageSize + 1} to{' '}
            {Math.min(currentPage * pageSize, filteredCrates.length)} of{' '}
            {filteredCrates.length} inspected crates
          </span>

          <div className="flex items-center gap-2">
            <button
              onClick={() => setCurrentPage((p) => Math.max(1, p - 1))}
              disabled={currentPage <= 1}
              className="p-1.5 rounded-lg bg-white border border-slate-200 text-slate-600 disabled:opacity-40 hover:text-slate-900 hover:bg-slate-50 transition"
            >
              <ChevronLeft className="w-4 h-4" />
            </button>
            <span className="font-mono font-semibold text-slate-700">
              {currentPage} / {totalPages}
            </span>
            <button
              onClick={() => setCurrentPage((p) => Math.min(totalPages, p + 1))}
              disabled={currentPage >= totalPages}
              className="p-1.5 rounded-lg bg-white border border-slate-200 text-slate-600 disabled:opacity-40 hover:text-slate-900 hover:bg-slate-50 transition"
            >
              <ChevronRight className="w-4 h-4" />
            </button>
          </div>
        </div>
      </div>

      {/* Snapshot & Detailed Inspection Modal */}
      {selectedCrate && (
        <div className="fixed inset-0 z-50 bg-black/60 backdrop-blur-sm flex items-center justify-center p-4">
          <div className="bg-white border border-sky-100 rounded-2xl max-w-3xl w-full overflow-hidden shadow-2xl animate-in fade-in zoom-in-95 duration-200">
            {/* Modal Header */}
            <div className="flex items-center justify-between p-4 border-b border-sky-100 bg-sky-50/50">
              <div className="flex items-center gap-3">
                <span className="text-base font-bold text-slate-900 font-mono">
                  {selectedCrate.crate_id}
                </span>
                <span
                  className={`text-xs px-2.5 py-0.5 rounded-full font-semibold border ${
                    selectedCrate.verdict_level === 'pass'
                      ? 'bg-emerald-50 text-emerald-700 border-emerald-300'
                      : 'bg-rose-50 text-rose-700 border-rose-300'
                  }`}
                >
                  {selectedCrate.verdict}
                </span>
              </div>
              <button
                onClick={() => setSelectedCrate(null)}
                className="p-1.5 rounded-lg text-slate-400 hover:text-slate-700 hover:bg-white transition"
              >
                <X className="w-5 h-5" />
              </button>
            </div>

            {/* Modal Content */}
            <div className="p-5 space-y-4 max-h-[80vh] overflow-y-auto">
              {/* High-Resolution Crate Snapshot */}
              <div className="rounded-xl overflow-hidden border border-slate-200 bg-black flex items-center justify-center">
                <img
                  src={selectedCrate.snapshot_url}
                  alt={selectedCrate.crate_id}
                  className="w-full max-h-96 object-contain"
                />
              </div>

              {/* Inspection Details Grid */}
              <div className="grid grid-cols-2 sm:grid-cols-4 gap-3 text-xs">
                <div className="p-3 rounded-xl bg-slate-50 border border-slate-200">
                  <div className="text-slate-500 text-[11px] font-semibold">Inspection Time</div>
                  <div className="font-mono font-bold text-slate-900 mt-0.5">
                    {selectedCrate.timestamp}
                  </div>
                </div>

                <div className="p-3 rounded-xl bg-slate-50 border border-slate-200">
                  <div className="text-slate-500 text-[11px] font-semibold">Packets Counted</div>
                  <div className="font-mono font-bold text-slate-900 mt-0.5">
                    {selectedCrate.total_packets} / {selectedCrate.expected_packets}
                  </div>
                </div>

                <div className="p-3 rounded-xl bg-slate-50 border border-slate-200">
                  <div className="text-slate-500 text-[11px] font-semibold">Total Volume</div>
                  <div className="font-mono font-bold text-sky-700 mt-0.5">
                    {selectedCrate.total_liters.toFixed(1)} Liters
                  </div>
                </div>

                <div className="p-3 rounded-xl bg-slate-50 border border-slate-200">
                  <div className="text-slate-500 text-[11px] font-semibold">Retail Valuation</div>
                  <div className="font-mono font-bold text-amber-700 mt-0.5">
                    ₹{selectedCrate.total_value_rs}
                  </div>
                </div>
              </div>

              {/* Overlap & Regulation Note if any */}
              {selectedCrate.overlap_note && (
                <div className="p-3 rounded-xl bg-sky-50 border border-sky-200 text-xs text-slate-700">
                  <span className="font-bold text-slate-900">Compliance Note: </span>
                  {selectedCrate.overlap_note}
                </div>
              )}
            </div>
          </div>
        </div>
      )}
    </div>
  );
};
